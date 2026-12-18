#![deny(clippy::all)]
// type_complexity: napi-derive generates code from the literal field types
// to drive its TS-binding output, so the `Option<Either<String, FunctionRef<…>>>`
// pattern can't be aliased away. Allow it crate-wide.
#![allow(clippy::type_complexity)]

use std::mem::take;
use std::result::Result as StdResult;

use napi::bindgen_prelude::*;
use napi_derive::napi;
use satteri_arena::{Arena, ArenaKind, Document, OffsetUnit};
use satteri_ast::commands::NodeLabel;
use satteri_ast::hast::mdast_arena_to_hast_arena_into;
#[cfg(feature = "mdx")]
use satteri_mdxjs::{compile_hast_arena, parse_error_to_message, simplify_plain_mdx_nodes};
use satteri_parser::{MdxError, Options, Positions};
use satteri_plugin_api::apply_mdast_commands_lenient_with_options;

mod generated;

/// Labels for the nodes whose queued edits an apply dropped, or `None` when it dropped none.
fn dropped_labels<K: ArenaKind>(
    arena: &Document<'_, K>,
    mut dropped: Vec<u32>,
) -> Option<Vec<String>> {
    if dropped.is_empty() {
        return None;
    }
    dropped.sort_unstable();
    dropped.dedup();
    Some(
        dropped
            .into_iter()
            .map(|id| NodeLabel::of(arena, id).to_string())
            .collect(),
    )
}

// V8 decodes non-ASCII UTF-8 far slower than it copies UTF-16, most of all on dense CJK text.
fn encode_output(value: String) -> Either<String, Utf16String> {
    if value.is_ascii() {
        Either::A(value)
    } else {
        Either::B(utf16_units(&value).into())
    }
}

/// Widens ASCII runs in bulk, where `encode_utf16().collect()` pushes one unit at a time.
fn utf16_units(value: &str) -> Vec<u16> {
    let mut units = Vec::with_capacity(value.len());
    let mut rest = value;
    loop {
        let bytes = rest.as_bytes();
        if bytes.first_chunk().is_some_and(is_ascii_block) {
            let run = ascii_prefix_len(bytes);
            units.extend(bytes[..run].iter().map(|&b| u16::from(b)));
            rest = &rest[run..];
            continue;
        }
        let mut chars = rest.chars();
        let Some(c) = chars.next() else { break };
        match u16::try_from(u32::from(c)) {
            Ok(unit) => units.push(unit),
            Err(_) => units.extend_from_slice(c.encode_utf16(&mut [0; 2])),
        }
        rest = chars.as_str();
    }
    units
}

fn is_ascii_block(block: &[u8; 16]) -> bool {
    u128::from_ne_bytes(*block) & 0x8080_8080_8080_8080_8080_8080_8080_8080 == 0
}

fn ascii_prefix_len(bytes: &[u8]) -> usize {
    let mut len = 0;
    while let Some(block) = bytes[len..].first_chunk()
        && is_ascii_block(block)
    {
        len += 16;
    }
    len + bytes[len..].iter().take_while(|b| b.is_ascii()).count()
}

/// Long sources arrive as UTF-8 bytes: napi transcodes any string V8 widened to two bytes far slower.
pub enum SourceArg<'a> {
    Text(String),
    Utf8(&'a [u8]),
}

impl FromNapiValue for SourceArg<'_> {
    unsafe fn from_napi_value(env: sys::napi_env, value: sys::napi_value) -> Result<Self> {
        // `Either` formats a mismatch error for every value that misses its first variant.
        let mut value_type = 0;
        // SAFETY: `env` and `value` are live napi handles, as `from_napi_value` requires.
        unsafe {
            check_status!(sys::napi_typeof(env, value, &mut value_type))?;
            if value_type == sys::ValueType::napi_string {
                String::from_napi_value(env, value).map(SourceArg::Text)
            } else {
                <&[u8]>::from_napi_value(env, value).map(SourceArg::Utf8)
            }
        }
    }
}

impl SourceArg<'_> {
    fn as_str(&self) -> Result<&str> {
        match self {
            SourceArg::Text(text) => Ok(text),
            SourceArg::Utf8(bytes) => simdutf8::basic::from_utf8(bytes)
                .map_err(|_| napi::Error::from_reason("source is not valid UTF-8")),
        }
    }
}

/// The JS package packs `Features` into these bits itself: unpacking an options
/// object here costs ~790 ns per call in named-property lookups, an integer ~0.
fn parser_options(parse_options: u32, mdx: bool) -> Options {
    let opts = Options::from_bits_truncate(parse_options);
    if mdx {
        opts | Options::ENABLE_MDX
    } else {
        opts
    }
}

// MDX compilation options (JS-facing)

/// Static optimization config passed from JavaScript.
#[cfg(feature = "mdx")]
#[napi(object)]
pub struct JsOptimizeStaticConfig {
    /// Component/element name to wrap collapsed HTML in (e.g. "Fragment", "div").
    pub component: String,
    /// Prop name for the HTML string (e.g. "set:html", "dangerouslySetInnerHTML").
    pub prop: String,
    /// If true, prop value is wrapped as `{ __html: "..." }` (React-style).
    pub wrap_prop_value: Option<bool>,
    /// Element tag names to exclude from collapsing.
    pub ignore_elements: Option<Vec<String>>,
}

/// MDX compile options passed from JavaScript.
#[cfg(feature = "mdx")]
#[napi(object)]
pub struct JsMdxOptions {
    /// Static subtree optimization. If provided, static subtrees are collapsed
    /// into raw HTML strings using the specified component and prop.
    pub optimize_static: Option<JsOptimizeStaticConfig>,
    /// Place to import automatic JSX runtimes from (e.g. "react", "preact").
    /// Default: "react".
    pub jsx_import_source: Option<String>,
    /// Whether to keep JSX instead of compiling it away. Default: false.
    pub jsx: Option<bool>,
    /// JSX runtime: "automatic" (default) or "classic".
    pub jsx_runtime: Option<String>,
    /// Whether to add extra info to error messages and use the development
    /// JSX runtime. Default: false.
    pub development: Option<bool>,
    /// Place to import a provider from (e.g. "@mdx-js/react").
    pub provider_import_source: Option<String>,
    /// Pragma for JSX in classic runtime (default: "React.createElement").
    pub pragma: Option<String>,
    /// Pragma for JSX fragments in classic runtime (default: "React.Fragment").
    pub pragma_frag: Option<String>,
    /// Where to import the pragma from in classic runtime (default: "react").
    pub pragma_import_source: Option<String>,
    /// Output format: "program" (default) or "function-body".
    pub output_format: Option<String>,
    /// Casing for HTML/SVG attribute names on plain (rehype-produced)
    /// elements. "react" (default) emits `className`, `htmlFor`, etc.;
    /// "html" emits `class`, `for`, `stroke-linecap`, etc.
    pub element_attribute_name_case: Option<String>,
    /// Casing for keys in `style` objects parsed from `style="…"` strings.
    /// "dom" (default) emits `{backgroundColor: …}`; "css" emits
    /// `{"background-color": …}`.
    pub style_property_name_case: Option<String>,
}

/// MDAST→HAST conversion options passed from JavaScript.
///
/// Input-only: `object_to_js = false` because `FunctionRef` only crosses
/// JS → Rust. A `JsConvertOptions` never gets serialized back to JS.
#[napi(object, object_to_js = false)]
pub struct JsConvertOptions {
    /// `<h2>` label opening the footnotes section. Default: `"Footnotes"`.
    pub footnote_label: Option<String>,
    /// Backref `<a>` content. Default: `"\u{21a9}"` (↩).
    pub footnote_back_content: Option<Either<String, FunctionRef<FnArgs<(u32, u32)>, String>>>,
    /// Backref `aria-label`. The token `{reference}` is replaced with the
    /// footnote number (`1`) or `number-K` (`1-2`) for repeated references.
    /// Default: `"Back to reference {reference}"`.
    pub footnote_back_label: Option<Either<String, FunctionRef<FnArgs<(u32, u32)>, String>>>,
    /// Prefix applied to footnote IDs to prevent DOM clobbering.
    /// Default: `"user-content-"`.
    pub clobber_prefix: Option<String>,
    /// Reparse raw HTML embedded in markdown into real HAST nodes. Default:
    /// false. Only effective in builds with the `from-html` feature.
    pub raw_html: Option<bool>,
}

fn js_backref_to_rust(
    env: Env,
    v: Either<String, FunctionRef<FnArgs<(u32, u32)>, String>>,
) -> satteri_ast::hast::Backref {
    match v {
        Either::A(s) => satteri_ast::hast::Backref::Template(s),
        Either::B(f) => satteri_ast::hast::Backref::Callback(Box::new(move |n, k| {
            // Fail-soft: callback errors → empty string. Conversion can't
            // return Result, and panicking would unwind across the FFI
            // boundary into UB.
            f.borrow_back(&env)
                .and_then(|callable| callable.call(FnArgs::from((n as u32, k as u32))))
                .unwrap_or_default()
        })),
    }
}

fn js_convert_options_to_rust(
    env: Env,
    opts: Option<JsConvertOptions>,
) -> satteri_ast::hast::ConvertOptions {
    let mut out = satteri_ast::hast::ConvertOptions::default();
    if let Some(js) = opts {
        if let Some(v) = js.footnote_label {
            out.footnote_label = v;
        }
        if let Some(v) = js.footnote_back_content {
            out.footnote_back_content = js_backref_to_rust(env, v);
        }
        if let Some(v) = js.footnote_back_label {
            out.footnote_back_label = js_backref_to_rust(env, v);
        }
        if let Some(v) = js.clobber_prefix {
            out.clobber_prefix = v;
        }
        #[cfg(feature = "from-html")]
        if let Some(v) = js.raw_html {
            out.raw_html = v;
        }
    }
    out
}

#[cfg(feature = "mdx")]
fn js_options_to_rust(opts: Option<JsMdxOptions>) -> satteri_mdxjs::Options {
    let mut options = satteri_mdxjs::Options::default();
    if let Some(js) = opts {
        if let Some(config) = js.optimize_static {
            options.optimize_static = Some(satteri_mdxjs::OptimizeStaticConfig {
                component: config.component,
                prop: config.prop,
                wrap_prop_value: config.wrap_prop_value.unwrap_or(false),
                ignore_elements: config.ignore_elements.unwrap_or_default(),
            });
        }
        if let Some(src) = js.jsx_import_source {
            options.jsx_import_source = Some(src);
        }
        if let Some(val) = js.jsx {
            options.jsx = val;
        }
        if let Some(rt) = js.jsx_runtime {
            options.jsx_runtime = Some(match rt.as_str() {
                "classic" => satteri_mdxjs::JsxRuntime::Classic,
                _ => satteri_mdxjs::JsxRuntime::Automatic,
            });
        }
        if let Some(val) = js.development {
            options.development = val;
        }
        if let Some(src) = js.provider_import_source {
            options.provider_import_source = Some(src);
        }
        if let Some(val) = js.pragma {
            options.pragma = Some(val);
        }
        if let Some(val) = js.pragma_frag {
            options.pragma_frag = Some(val);
        }
        if let Some(val) = js.pragma_import_source {
            options.pragma_import_source = Some(val);
        }
        if let Some(fmt) = js.output_format {
            options.output_format = match fmt.as_str() {
                "function-body" => satteri_mdxjs::OutputFormat::FunctionBody,
                _ => satteri_mdxjs::OutputFormat::Program,
            };
        }
        if let Some(case) = js.element_attribute_name_case {
            options.element_attribute_name_case = match case.as_str() {
                "html" => satteri_mdxjs::ElementAttributeNameCase::Html,
                _ => satteri_mdxjs::ElementAttributeNameCase::React,
            };
        }
        if let Some(case) = js.style_property_name_case {
            options.style_property_name_case = match case.as_str() {
                "css" => satteri_mdxjs::StylePropertyNameCase::Css,
                _ => satteri_mdxjs::StylePropertyNameCase::Dom,
            };
        }
    }
    options
}

// MDX compilation

/// Compile MDX source directly to JavaScript.
#[cfg(feature = "mdx")]
#[napi]
pub fn compile_mdx(
    env: Env,
    source: String,
    options: Option<JsMdxOptions>,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
) -> Result<String> {
    let opts = js_options_to_rust(options);
    let parse_opts = parser_options(parse_options, true);
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    with_source_document(&source, parse_opts, |mdast, mdx_errors| {
        if let Some(error) = mdx_errors.first() {
            return Err(napi::Error::from_reason(
                parse_error_to_message(&source, error.offset, &error.message).to_string(),
            ));
        }
        let mut hast =
            satteri_ast::hast::mdast_arena_to_hast_arena_with_options(mdast, &convert_opts);
        hast.mdx = true;
        compile_hast_arena(&hast, &opts).map_err(|e| napi::Error::from_reason(e.to_string()))
    })
}

// Direct rendering (no handle needed)

/// Parse Markdown source and return HTML string directly.
#[napi]
pub fn parse_to_html(
    env: Env,
    source: String,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
) -> Result<String> {
    let opts = parser_options(parse_options, false);
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    let (arena, _) = parse_owned(&source, opts, Positions::Track, None);
    Ok(satteri_ast::mdast_to_html_with_options(
        &arena,
        &convert_opts,
    ))
}

// Handle-based API: arena stays in Rust, no buffer copies to JS.
//
// MDAST and HAST arenas use distinct external types (`MdastHandle` /
// `HastHandle`) so napi-rs catches mismatches on kind-sensitive entry
// points like `render_handle` (HAST-only) or `apply_commands_to_mdast_handle`
// (MDAST-only) at runtime via External TypeId checks.
//
// Kind-agnostic ops (read source, drop, (de)serialize, get/set node data)
// take `Either<&MdastHandle, &HastHandle>` so JS callers don't need
// duplicated entry points for operations whose Rust body is identical
// across kinds.

use std::cell::RefCell;
use std::sync::Mutex;

use napi::bindgen_prelude::Either;
use satteri_arena::{Hast, Mdast};

type SourceDocument<'a> = Document<'a, Mdast>;

type MdastHandle = External<Mutex<Arena<Mdast>>>;
type HastHandle = External<Mutex<Arena<Hast>>>;
type AnyHandle<'a> = Either<&'a MdastHandle, &'a HastHandle>;

fn parse_source<'a>(
    source: &'a str,
    options: Options,
    positions: Positions,
    storage: Option<SourceDocument<'static>>,
) -> (SourceDocument<'a>, Vec<MdxError>) {
    satteri_parser::parse_document(source, options, positions, storage)
}

fn parse_owned(
    source: &str,
    options: Options,
    positions: Positions,
    reuse: Option<Arena<Mdast>>,
) -> (Arena<Mdast>, Vec<MdxError>) {
    let (document, errors) = parse_source(source, options, positions, reuse);
    (document.into_owned(), errors)
}

fn with_source_document<R, E>(
    source: &str,
    options: Options,
    run: impl FnOnce(&SourceDocument<'_>, &[MdxError]) -> StdResult<R, E>,
) -> StdResult<R, E> {
    let storage = MDAST_ARENA_POOL.with(|pool| pool.borrow_mut().pop());
    let (document, errors) = parse_source(source, options, Positions::Skip, storage);
    let result = run(&document, &errors);
    if result.is_ok() {
        release_mdast_arena(document.into_reusable());
    }
    result
}

// Direct rendering and plugin handles reuse the same MDAST storage. Bound both
// the number of spares and their capacity after unusually large documents.
const ARENA_POOL_MAX: usize = 4;

// Oversized bursts go back to the allocator instead of pinning the pool.
const ARENA_POOL_MAX_RETAINED_BYTES: usize = 8 * 1024 * 1024;

thread_local! {
    static MDAST_ARENA_POOL: RefCell<Vec<Arena<Mdast>>>
        = const { RefCell::new(Vec::new()) };
    static HAST_ARENA_POOL: RefCell<Vec<Arena<Hast>>>
        = const { RefCell::new(Vec::new()) };
}

/// A pooled zero-capacity placeholder would shadow the real grown arena below it in the LIFO pool.
fn poolable<K: ArenaKind>(arena: &Arena<K>) -> bool {
    let retained = arena.retained_bytes();
    retained > 0 && retained <= ARENA_POOL_MAX_RETAINED_BYTES
}

fn acquire_mdast_arena() -> Arena<Mdast> {
    MDAST_ARENA_POOL
        .with(|p| p.borrow_mut().pop())
        .unwrap_or_default()
}

fn release_mdast_arena(arena: Arena<Mdast>) {
    if !poolable(&arena) {
        return;
    }
    MDAST_ARENA_POOL.with(|p| {
        let mut pool = p.borrow_mut();
        if pool.len() < ARENA_POOL_MAX {
            pool.push(arena);
        }
    });
}

fn acquire_hast_arena() -> Arena<Hast> {
    HAST_ARENA_POOL
        .with(|p| p.borrow_mut().pop())
        .unwrap_or_default()
}

fn release_hast_arena(arena: Arena<Hast>) {
    if !poolable(&arena) {
        return;
    }
    HAST_ARENA_POOL.with(|p| {
        let mut pool = p.borrow_mut();
        if pool.len() < ARENA_POOL_MAX {
            pool.push(arena);
        }
    });
}

/// The two-stage fallback goes through a pooled HAST arena; the direct emitter needs none.
fn mdast_to_html_pooled(
    mdast: &Document<'_, Mdast>,
    convert_opts: &satteri_ast::hast::ConvertOptions,
) -> String {
    if let Some(html) = satteri_ast::try_mdast_to_html_fused(mdast, convert_opts) {
        return html;
    }
    let hast = mdast_arena_to_hast_arena_into(mdast, convert_opts, acquire_hast_arena());
    let html = satteri_ast::hast::hast_arena_to_html(&hast);
    release_hast_arena(hast);
    html
}

fn make_parse_fn(mdx: bool, parse_options: u32) -> impl Fn(&str) -> Arena<Mdast> {
    move |source: &str| -> Arena<Mdast> {
        let opts = Options::from_bits_truncate(parse_options);
        let (mut parsed, _errors) = parse_owned(source, opts, Positions::Track, None);
        parsed.mdx = mdx;
        parsed.parse_options = parse_options;
        parsed
    }
}

/// A subscription passed from JS.
#[napi(object)]
pub struct JsSubscription {
    pub node_type: u8,
    pub tag_filter: Vec<String>,
}

/// Shared head of the handle-creation pipelines: acquire a pooled MDAST arena,
/// parse `source` into it (with or without position tracking), surface the
/// first MDX parse error (MDX callers only; plain-markdown parses never
/// produce any, so those entry points ignore the list), and stamp
/// `parse_options` on the arena.
///
/// On an MDX parse error the arena is dropped rather than pooled, so a
/// half-built error state never poisons the pool.
fn parse_mdast_pooled(
    source: &str,
    opts: Options,
    mdx: bool,
    track_positions: bool,
) -> Result<Arena<Mdast>> {
    let reuse = acquire_mdast_arena();
    let positions = if track_positions {
        Positions::Track
    } else {
        Positions::Skip
    };
    let (mut mdast, mdx_errors) = parse_owned(source, opts, positions, Some(reuse));
    #[cfg(feature = "mdx")]
    if mdx && let Some(error) = mdx_errors.first() {
        return Err(napi::Error::from_reason(
            parse_error_to_message(source, error.offset, &error.message).to_string(),
        ));
    }
    #[cfg(not(feature = "mdx"))]
    let _ = (mdx, mdx_errors);
    mdast.parse_options = opts.bits();
    Ok(mdast)
}

/// Shared pipeline behind the four `create*HastHandle*` exports: parse into a
/// pooled MDAST arena → optional frontmatter extraction → MDAST→HAST
/// conversion into a second pooled arena → release the MDAST arena back to
/// the pool → stamp the HAST arena's flags.
fn create_hast_handle_impl(
    env: Env,
    source: &str,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
    mdx: bool,
    track_positions: bool,
    want_frontmatter: bool,
) -> Result<(HastHandle, Option<JsFrontmatter>)> {
    let opts = parser_options(parse_options, mdx);
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    let mdast = parse_mdast_pooled(source, opts, mdx, track_positions)?;
    let frontmatter = if want_frontmatter {
        extract_mdast_frontmatter(&mdast)
    } else {
        None
    };
    let mut hast = mdast_arena_to_hast_arena_into(&mdast, &convert_opts, acquire_hast_arena());
    release_mdast_arena(mdast);
    hast.mdx = mdx;
    hast.parse_options = opts.bits();
    Ok((External::new(Mutex::new(hast)), frontmatter))
}

/// Parse markdown source into an MDAST arena handle.
///
/// `track_positions` (default `true`) controls whether `position` is recorded
/// on nodes. The plugin pipeline passes `false` when no plugin reads positions,
/// skipping the `LineIndex` build + per-node line/column lookups (~15% of parse).
#[napi]
pub fn create_mdast_handle(
    source: String,
    parse_options: u32,
    track_positions: Option<bool>,
) -> Result<MdastHandle> {
    let opts = parser_options(parse_options, false);
    let mut arena = parse_mdast_pooled(&source, opts, false, track_positions.unwrap_or(true))?;
    arena.mdx = false;
    Ok(External::new(Mutex::new(arena)))
}

/// Parse MDX source into an MDAST arena handle.
#[cfg(feature = "mdx")]
#[napi]
pub fn create_mdx_mdast_handle(
    source: String,
    parse_options: u32,
    track_positions: Option<bool>,
) -> Result<MdastHandle> {
    let opts = parser_options(parse_options, true);
    let mut arena = parse_mdast_pooled(&source, opts, true, track_positions.unwrap_or(true))?;
    arena.mdx = true;
    Ok(External::new(Mutex::new(arena)))
}

/// One boundary crossing instead of create + serialize + drop; only the plugin path needs a live handle.
#[napi]
pub fn parse_mdast_wire<'env>(
    env: &'env Env,
    source: String,
    parse_options: u32,
    mdx: bool,
    track_positions: Option<bool>,
) -> Result<Either<BufferSlice<'env>, Uint8Array>> {
    let opts = parser_options(parse_options, mdx);
    let arena = parse_mdast_pooled(&source, opts, mdx, track_positions.unwrap_or(true))?;
    let buf = arena.to_raw_buffer();
    release_mdast_arena(arena);
    wire_out(env, buf)
}

/// One-crossing parse + convert + serialize for the no-plugin hast tree functions.
#[napi]
pub fn parse_hast_wire<'env>(
    env: &'env Env,
    source: String,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
    mdx: bool,
    track_positions: Option<bool>,
) -> Result<Either<BufferSlice<'env>, Uint8Array>> {
    let opts = parser_options(parse_options, mdx);
    let convert_opts = js_convert_options_to_rust(*env, convert_options);
    let mdast = parse_mdast_pooled(&source, opts, mdx, track_positions.unwrap_or(true))?;
    let hast = mdast_arena_to_hast_arena_into(&mdast, &convert_opts, acquire_hast_arena());
    release_mdast_arena(mdast);
    let buf = hast.to_raw_buffer();
    release_hast_arena(hast);
    wire_out(env, buf)
}

/// Frontmatter extracted from an MDAST arena.
#[napi(object)]
pub struct JsFrontmatter {
    /// Either `"yaml"` or `"toml"`.
    pub kind: String,
    /// Raw frontmatter content between the delimiters (no `---`/`+++` lines).
    pub value: String,
}

/// Return the first YAML or TOML frontmatter block in the MDAST arena, if any.
/// Walks the root node's direct children and returns the first yaml/toml literal.
#[napi]
pub fn get_mdast_frontmatter(handle: &MdastHandle) -> Result<Option<JsFrontmatter>> {
    let arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    Ok(extract_mdast_frontmatter(&arena))
}

/// Below this, a V8-owned copy beats the ~700 ns external-buffer registration `Uint8Array::new` pays.
const SMALL_WIRE_LIMIT: usize = 8192;

fn wire_out<'env>(env: &'env Env, buf: Vec<u8>) -> Result<Either<BufferSlice<'env>, Uint8Array>> {
    // emnapi builds a Buffer copy from `globalThis.Buffer`, which browsers do not have.
    if !cfg!(target_family = "wasm") && buf.len() <= SMALL_WIRE_LIMIT {
        return Ok(Either::A(BufferSlice::copy_from(env, &buf)?));
    }
    Ok(Either::B(Uint8Array::new(buf)))
}

#[napi(object)]
pub struct JsSerializeOptions {
    /// Write offsets in UTF-8 bytes for `Arena::from_raw_buffer` in Rust, which
    /// `MdastReader` and `HastReader` refuse. Default: `false`.
    pub byte_offsets: Option<bool>,
}

/// Serialize a handle's arena to the wire-format buffer JS instantiates a
/// reader from. The kind tag in the header tells the JS side whether to
/// pick `MdastReader` or `HastReader`.
#[napi]
pub fn serialize_handle<'env>(
    env: &'env Env,
    handle: AnyHandle,
    options: Option<JsSerializeOptions>,
) -> Result<Either<BufferSlice<'env>, Uint8Array>> {
    let unit = if options.and_then(|o| o.byte_offsets).unwrap_or(false) {
        OffsetUnit::Byte
    } else {
        OffsetUnit::Utf16
    };
    let buf = match handle {
        Either::A(h) => h
            .lock()
            .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?
            .to_raw_buffer_in(unit),
        Either::B(h) => h
            .lock()
            .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?
            .to_raw_buffer_in(unit),
    };
    wire_out(env, buf)
}

/// Get the source string from a handle. Kind-agnostic: source is the
/// original markdown/MDX input and is identical across MDAST and HAST.
#[napi]
pub fn get_handle_source(handle: AnyHandle) -> Result<String> {
    let s = match handle {
        Either::A(h) => h
            .lock()
            .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?
            .source()
            .to_string(),
        Either::B(h) => h
            .lock()
            .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?
            .source()
            .to_string(),
    };
    Ok(s)
}

/// Describe nodes the way command errors do ("the paragraph at 3:1"), for warnings raised in JS.
#[napi]
pub fn node_labels(handle: AnyHandle, node_ids: Vec<u32>) -> Result<Vec<String>> {
    fn labels<K: ArenaKind>(arena: &Mutex<Arena<K>>, node_ids: &[u32]) -> Result<Vec<String>> {
        let arena = arena
            .lock()
            .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
        Ok(node_ids
            .iter()
            .map(|&id| NodeLabel::of(&arena, id).to_string())
            .collect())
    }
    match handle {
        Either::A(h) => labels(h, &node_ids),
        Either::B(h) => labels(h, &node_ids),
    }
}

/// Set the `data` blob (JSON bytes) for a node. Works for both MDAST and
/// HAST handles — `node_data` is a per-node JSON blob with no kind-specific
/// shape on the Rust side.
#[napi]
pub fn set_node_data(handle: AnyHandle, node_id: u32, json: Uint8Array) -> Result<()> {
    match handle {
        Either::A(h) => h
            .lock()
            .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?
            .set_node_data(node_id, json.to_vec()),
        Either::B(h) => h
            .lock()
            .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?
            .set_node_data(node_id, json.to_vec()),
    }
    Ok(())
}

/// Walk an MDAST handle's arena and return matched nodes as a flat binary buffer.
#[napi]
pub fn walk_mdast_handle<'env>(
    env: &'env Env,
    handle: &MdastHandle,
    subscriptions: Vec<JsSubscription>,
) -> Result<Either<BufferSlice<'env>, Uint8Array>> {
    let arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let subs: Vec<satteri_ast::walk::Subscription> = subscriptions
        .into_iter()
        .map(|s| satteri_ast::walk::Subscription {
            node_type: s.node_type,
            tag_filter: s.tag_filter,
        })
        .collect();
    wire_out(env, satteri_ast::walk::walk_mdast(&arena, &subs))
}

/// Apply a command buffer to an MDAST handle in-place. Returns the labels of the
/// nodes whose edits were dropped because the node had been removed or replaced by
/// the time they applied; the JS pipeline warns when there are any.
#[napi]
pub fn apply_commands_to_mdast_handle(
    handle: &MdastHandle,
    command_buf: Uint8Array,
) -> Result<Option<Vec<String>>> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let (new_arena, dropped) = apply_mdast_commands(&mut arena, &command_buf)?;
    *arena = new_arena;
    Ok(dropped)
}

// A failed command application consumes the old tree, just like the fused tails.
// Inline this per-pass wrapper to avoid adding a hot call boundary.
#[inline(always)]
fn apply_mdast_commands(
    arena: &mut Arena<Mdast>,
    commands: &[u8],
) -> Result<(Arena<Mdast>, Option<Vec<String>>)> {
    let owned = take(arena);
    let parse = make_parse_fn(owned.mdx, owned.parse_options);
    let options = satteri_plugin_api::MdastCommandOptions {
        escape_raw_html_braces: owned.mdx,
    };
    let (updated, dropped) =
        apply_mdast_commands_lenient_with_options(owned, commands, &parse, options)
            .map_err(|e| napi::Error::from_reason(format!("command error: {e}")))?;
    let dropped = dropped_labels(&updated, dropped);
    Ok((updated, dropped))
}

/// Convert an MDAST handle to a HAST handle. The MDAST handle is consumed (emptied).
#[napi]
pub fn convert_mdast_to_hast_handle(
    env: Env,
    handle: &MdastHandle,
    convert_options: Option<JsConvertOptions>,
) -> Result<HastHandle> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let mdx = arena.mdx;
    let parse_options = arena.parse_options;
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    let owned = take(&mut *arena);
    let mut hast = mdast_arena_to_hast_arena_into(&owned, &convert_opts, acquire_hast_arena());
    release_mdast_arena(owned);
    hast.mdx = mdx;
    hast.parse_options = parse_options;
    Ok(External::new(Mutex::new(hast)))
}

/// Apply MDAST commands and convert to HAST handle in one step.
/// The MDAST handle is consumed (emptied).
#[napi]
pub fn apply_commands_and_convert_to_hast_handle(
    env: Env,
    handle: &MdastHandle,
    command_buf: Uint8Array,
    convert_options: Option<JsConvertOptions>,
) -> Result<HastHandle> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let mdx = arena.mdx;
    let parse_options = arena.parse_options;
    let parse_markdown = make_parse_fn(mdx, parse_options);
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    let owned = take(&mut *arena);
    let options = satteri_plugin_api::MdastCommandOptions {
        escape_raw_html_braces: mdx,
    };
    let mutated = satteri_plugin_api::apply_mdast_commands_with_options(
        owned,
        &command_buf,
        &parse_markdown,
        options,
    )
    .map_err(|e| napi::Error::from_reason(format!("command error: {e}")))?;
    let mut hast_arena =
        mdast_arena_to_hast_arena_into(&mutated, &convert_opts, acquire_hast_arena());
    release_mdast_arena(mutated);
    hast_arena.mdx = mdx;
    hast_arena.parse_options = parse_options;
    Ok(External::new(Mutex::new(hast_arena)))
}

/// Extract frontmatter from an MDAST arena's root direct children, or `None`
/// when there's no yaml/toml block at root. Shared by handle and one-shot calls.
fn extract_mdast_frontmatter(mdast: &Document<'_, Mdast>) -> Option<JsFrontmatter> {
    use satteri_arena::StringRef;
    use satteri_ast::mdast::node::MdastNodeType;

    if mdast.is_empty() {
        return None;
    }
    for &child_id in mdast.get_children(0) {
        let node = mdast.get_node(child_id);
        let kind = match MdastNodeType::from_u8(node.node_type) {
            Some(MdastNodeType::Yaml) => "yaml",
            Some(MdastNodeType::Toml) => "toml",
            _ => continue,
        };
        let type_data = mdast.get_type_data(child_id);
        if type_data.len() < 8 {
            continue;
        }
        let sr = StringRef::from_bytes(&type_data[0..8]);
        let value = mdast.get_str(sr).to_string();
        return Some(JsFrontmatter {
            kind: kind.to_string(),
            value,
        });
    }
    None
}

/// Apply MDAST commands, extract frontmatter, convert to HAST, and render HTML
/// in one NAPI call. Frontmatter reflects plugin edits to YAML/TOML nodes.
#[napi]
pub fn apply_mdast_commands_and_convert_and_render(
    env: Env,
    handle: &MdastHandle,
    command_buf: Uint8Array,
    convert_options: Option<JsConvertOptions>,
) -> Result<MarkdownHtmlOneShot> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    let (mutated, dropped) = apply_mdast_commands(&mut arena, &command_buf)?;
    let frontmatter = extract_mdast_frontmatter(&mutated);
    let html = mdast_to_html_pooled(&mutated, &convert_opts);
    release_mdast_arena(mutated);
    Ok(MarkdownHtmlOneShot {
        html: encode_output(html),
        frontmatter,
        dropped_edits: dropped,
    })
}

/// Fused tail for `mdxToJs` when there's an MDAST plugin but no HAST plugin.
/// Apply → extract frontmatter → convert → simplify → compile, all in one
/// NAPI roundtrip.
#[cfg(feature = "mdx")]
#[napi]
pub fn apply_mdast_commands_and_convert_and_compile(
    env: Env,
    handle: &MdastHandle,
    command_buf: Uint8Array,
    options: Option<JsMdxOptions>,
    convert_options: Option<JsConvertOptions>,
) -> Result<MdxJsOneShot> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let mdx = arena.mdx;
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    let (mutated, dropped) = apply_mdast_commands(&mut arena, &command_buf)?;
    let frontmatter = extract_mdast_frontmatter(&mutated);
    let mut hast_arena =
        mdast_arena_to_hast_arena_into(&mutated, &convert_opts, acquire_hast_arena());
    hast_arena.mdx = mdx;
    release_mdast_arena(mutated);
    let code = compile_hast(&mut hast_arena, options)?;
    release_hast_arena(hast_arena);
    Ok(MdxJsOneShot {
        code: encode_output(code),
        frontmatter,
        dropped_edits: dropped,
    })
}

/// Parse markdown source and convert to HAST. Returns an opaque handle.
/// The arena stays in Rust memory, no buffer is copied to JS.
#[napi]
pub fn create_hast_handle(
    env: Env,
    source: String,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
    track_positions: Option<bool>,
) -> Result<HastHandle> {
    let (handle, _) = create_hast_handle_impl(
        env,
        &source,
        parse_options,
        convert_options,
        false,
        track_positions.unwrap_or(true),
        false,
    )?;
    Ok(handle)
}

/// Parse an HTML string into structured HAST (elements, text, comments).
/// Parses as a fragment when `fragment` is set, keeping the top-level nodes as
/// they are instead of implying `<html>`/`<head>`/`<body>`. `space` picks the
/// namespace a fragment's own top-level content parses in: "html" or "svg".
/// Returns an opaque handle; the arena stays in Rust memory.
#[cfg(feature = "from-html")]
#[napi]
pub fn create_hast_handle_from_html(
    html: String,
    fragment: Option<bool>,
    space: Option<String>,
) -> Result<HastHandle> {
    let space = match space.as_deref() {
        None | Some("html") => satteri_ast::hast::HtmlSpace::Html,
        Some("svg") => satteri_ast::hast::HtmlSpace::Svg,
        Some(other) => {
            return Err(Error::from_reason(format!(
                "`space` must be \"html\" or \"svg\", got {other:?}"
            )));
        }
    };
    let mut hast = if fragment.unwrap_or(false) {
        satteri_ast::hast::html_fragment_to_hast_arena(&html, space)
    } else {
        satteri_ast::hast::html_to_hast_arena(&html)
    };
    hast.mdx = false;
    hast.parse_options = 0;
    Ok(External::new(Mutex::new(hast)))
}

/// Parse MDX source and convert to HAST. Returns an opaque handle.
#[cfg(feature = "mdx")]
#[napi]
pub fn create_mdx_hast_handle(
    env: Env,
    source: String,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
    track_positions: Option<bool>,
) -> Result<HastHandle> {
    let (handle, _) = create_hast_handle_impl(
        env,
        &source,
        parse_options,
        convert_options,
        true,
        track_positions.unwrap_or(true),
        false,
    )?;
    Ok(handle)
}

/// Parse + frontmatter + HAST conversion in one crossing (HAST-plugin path
/// head). Returns a `[handle, frontmatter]` pair.
#[napi]
pub fn create_hast_handle_with_frontmatter(
    env: Env,
    source: String,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
    track_positions: Option<bool>,
) -> Result<(HastHandle, Option<JsFrontmatter>)> {
    create_hast_handle_impl(
        env,
        &source,
        parse_options,
        convert_options,
        false,
        track_positions.unwrap_or(true),
        true,
    )
}

/// MDX variant of [`create_hast_handle_with_frontmatter`].
#[cfg(feature = "mdx")]
#[napi]
pub fn create_mdx_hast_handle_with_frontmatter(
    env: Env,
    source: String,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
    track_positions: Option<bool>,
) -> Result<(HastHandle, Option<JsFrontmatter>)> {
    create_hast_handle_impl(
        env,
        &source,
        parse_options,
        convert_options,
        true,
        track_positions.unwrap_or(true),
        true,
    )
}

/// Walk a HAST handle's arena and return matched nodes as a flat binary buffer.
#[napi]
pub fn walk_handle<'env>(
    env: &'env Env,
    handle: &HastHandle,
    subscriptions: Vec<JsSubscription>,
) -> Result<Either<BufferSlice<'env>, Uint8Array>> {
    let arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let subs: Vec<satteri_ast::walk::Subscription> = subscriptions
        .into_iter()
        .map(|s| satteri_ast::walk::Subscription {
            node_type: s.node_type,
            tag_filter: s.tag_filter,
        })
        .collect();
    wire_out(env, satteri_ast::walk::walk_hast(&arena, &subs))
}

/// Apply a command buffer to a HAST handle's arena in-place. Returns the labels
/// of the nodes whose edits were dropped, as `apply_commands_to_mdast_handle` does.
#[napi]
pub fn apply_commands_to_handle(
    handle: &HastHandle,
    command_buf: Uint8Array,
) -> Result<Option<Vec<String>>> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;

    let owned = take(&mut *arena);
    let (new_arena, dropped) = satteri_plugin_api::apply_hast_commands_lenient(owned, &command_buf)
        .map_err(|e| napi::Error::from_reason(format!("command error: {e}")))?;
    let dropped = dropped_labels(&new_arena, dropped);
    *arena = new_arena;
    Ok(dropped)
}

/// Render a JS-built HAST tree, encoded as an op-stream document, to HTML.
/// Backs `hastToHtml`: no handle is involved, and the output is the exact
/// serialization, without the trailing newline a rendered document carries.
#[napi]
pub fn render_hast_opstream(ops: Uint8Array) -> Result<String> {
    let arena = satteri_plugin_api::hast_arena_from_opstream(&ops)
        .map_err(|e| napi::Error::from_reason(format!("command error: {e}")))?;
    let mut html = String::with_capacity(arena.string_pool().len());
    satteri_ast::hast::render_node(0, &arena, &mut html, false, false);
    Ok(html)
}

/// Render a HAST handle's arena to HTML. Does not consume the handle.
#[napi]
pub fn render_handle(handle: &HastHandle) -> Result<String> {
    let arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    Ok(satteri_ast::hast::hast_arena_to_html(&arena))
}

/// Result of the fused apply + render tail. `dropped_edits` mirrors what
/// `apply_commands_to_handle` returns.
#[napi(object)]
pub struct RenderHtmlOneShot {
    pub html: Either<String, Utf16String>,
    pub dropped_edits: Option<Vec<String>>,
}

/// Fused tail step for `markdownToHtml` with a HAST plugin: apply the plugin's
/// command buffer, render the resulting HAST to HTML, and leave the handle
/// drained, all in one NAPI roundtrip. Saves the `apply` + `render` + `drop`
/// crossings of the handle-based pipeline.
///
/// The handle keeps existing (callers can still `dropHandle` it on the JS
/// side if they want explicit cleanup), but the arena inside is left empty so
/// the next access sees no state and the underlying allocations are freed.
#[napi]
pub fn apply_commands_and_render_handle(
    handle: &HastHandle,
    command_buf: Uint8Array,
) -> Result<RenderHtmlOneShot> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let owned = take(&mut *arena);
    let (new_arena, dropped) = satteri_plugin_api::apply_hast_commands_lenient(owned, &command_buf)
        .map_err(|e| napi::Error::from_reason(format!("command error: {e}")))?;
    let html = satteri_ast::hast::hast_arena_to_html(&new_arena);
    let dropped_edits = dropped_labels(&new_arena, dropped);
    // The handle keeps the empty replacement; reclaiming here saves a `dropHandle` crossing.
    release_hast_arena(new_arena);
    Ok(RenderHtmlOneShot {
        html: encode_output(html),
        dropped_edits,
    })
}

/// Result of the fused apply + compile tail; see [`RenderHtmlOneShot`].
#[cfg(feature = "mdx")]
#[napi(object)]
pub struct CompileJsOneShot {
    pub code: Either<String, Utf16String>,
    pub dropped_edits: Option<Vec<String>>,
}

/// Same as `apply_commands_and_render_handle` but for the MDX → JS path.
/// Fuses apply + simplify + compile + drop.
#[cfg(feature = "mdx")]
#[napi]
pub fn apply_commands_and_compile_handle(
    handle: &HastHandle,
    command_buf: Uint8Array,
    options: Option<JsMdxOptions>,
) -> Result<CompileJsOneShot> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let owned = take(&mut *arena);
    let (mut new_arena, dropped) =
        satteri_plugin_api::apply_hast_commands_lenient(owned, &command_buf)
            .map_err(|e| napi::Error::from_reason(format!("command error: {e}")))?;
    let dropped_edits = dropped_labels(&new_arena, dropped);
    let code = compile_hast(&mut new_arena, options)?;
    release_hast_arena(new_arena);
    Ok(CompileJsOneShot {
        code: encode_output(code),
        dropped_edits,
    })
}

/// One-shot result returned by the no-plugin fast path and the MDAST-plugin
/// fused tail. `dropped_edits` is only ever set on the fused-tail path (the
/// fast path applies no commands).
#[napi(object)]
pub struct MarkdownHtmlOneShot {
    pub html: Either<String, Utf16String>,
    pub frontmatter: Option<JsFrontmatter>,
    pub dropped_edits: Option<Vec<String>>,
}

/// Fast path: parse markdown → MDAST → HAST → HTML, plus extract frontmatter,
/// in a single NAPI roundtrip. Used by `markdownToHtml` when the caller didn't
/// configure any plugins. Skips 5 of the 6 NAPI crossings the handle-based
/// path makes (createMdast, getFrontmatter, convertToHast, dropMdast, render,
/// dropHast → just one call).
#[napi]
pub fn markdown_to_html_fast(
    env: Env,
    #[napi(ts_arg_type = "string | Uint8Array")] source: SourceArg,
    parse_options: u32,
    convert_options: Option<JsConvertOptions>,
) -> Result<MarkdownHtmlOneShot> {
    let source = source.as_str()?;
    let opts = parser_options(parse_options, false);
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    // Skip position tracking entirely: HTML output never reads positions, so
    // the per-node `cursor.offset_to_line_col` calls + `LineIndex` per-line
    // ASCII scan are pure waste in this code path.
    with_source_document(source, opts, |mdast, _| {
        let frontmatter = extract_mdast_frontmatter(mdast);
        let html = mdast_to_html_pooled(mdast, &convert_opts);
        Ok(MarkdownHtmlOneShot {
            html: encode_output(html),
            frontmatter,
            dropped_edits: None,
        })
    })
}

/// One-shot result returned by the no-plugin `mdxToJs` fast path and the
/// MDAST-plugin fused tail; see [`MarkdownHtmlOneShot`].
#[cfg(feature = "mdx")]
#[napi(object)]
pub struct MdxJsOneShot {
    pub code: Either<String, Utf16String>,
    pub frontmatter: Option<JsFrontmatter>,
    pub dropped_edits: Option<Vec<String>>,
}

/// Shared body of the `*ToJsFast` exports. `mdx` picks the parser; plain parses
/// never produce MDX errors, so the check below is a no-op for them.
#[cfg(feature = "mdx")]
fn to_js_fast_impl(
    env: Env,
    source: &str,
    parse_options: u32,
    options: Option<JsMdxOptions>,
    convert_options: Option<JsConvertOptions>,
    mdx: bool,
) -> Result<MdxJsOneShot> {
    let opts = parser_options(parse_options, mdx);
    let convert_opts = js_convert_options_to_rust(env, convert_options);
    // Skip the LineIndex + per-node line/col work; byte offsets still flow to
    // the HAST arena, so codegen resolves dev `__source` / error line:col via
    // `Location`.
    with_source_document(source, opts, |mdast, mdx_errors| {
        if let Some(error) = mdx_errors.first() {
            return Err(napi::Error::from_reason(
                parse_error_to_message(source, error.offset, &error.message).to_string(),
            ));
        }
        let frontmatter = extract_mdast_frontmatter(mdast);
        let hast_reuse = acquire_hast_arena();
        let mut hast = mdast_arena_to_hast_arena_into(mdast, &convert_opts, hast_reuse);
        hast.mdx = mdx;
        let code = compile_hast(&mut hast, options)?;
        release_hast_arena(hast);
        Ok(MdxJsOneShot {
            code: encode_output(code),
            frontmatter,
            dropped_edits: None,
        })
    })
}

/// Fast path: parse MDX → MDAST → HAST → JS, plus extract frontmatter, in a
/// single NAPI roundtrip. Used by `mdxToJs` when the caller didn't configure
/// any plugins. Skips 5 of the 6 NAPI crossings the handle-based path makes.
#[cfg(feature = "mdx")]
#[napi]
pub fn mdx_to_js_fast(
    env: Env,
    #[napi(ts_arg_type = "string | Uint8Array")] source: SourceArg,
    parse_options: u32,
    options: Option<JsMdxOptions>,
    convert_options: Option<JsConvertOptions>,
) -> Result<MdxJsOneShot> {
    let source = source.as_str()?;
    to_js_fast_impl(env, source, parse_options, options, convert_options, true)
}

/// Plain-Markdown variant of [`mdx_to_js_fast`]: MDX syntax stays literal text.
/// Used by `markdownToJs` when the caller didn't configure any plugins.
#[cfg(feature = "mdx")]
#[napi]
pub fn markdown_to_js_fast(
    env: Env,
    #[napi(ts_arg_type = "string | Uint8Array")] source: SourceArg,
    parse_options: u32,
    options: Option<JsMdxOptions>,
    convert_options: Option<JsConvertOptions>,
) -> Result<MdxJsOneShot> {
    let source = source.as_str()?;
    to_js_fast_impl(env, source, parse_options, options, convert_options, false)
}

/// Compile a HAST handle's arena to MDX JavaScript. Does not consume the handle.
#[cfg(feature = "mdx")]
#[napi]
pub fn compile_handle(handle: &HastHandle, options: Option<JsMdxOptions>) -> Result<String> {
    let mut arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    compile_hast(&mut arena, options)
}

#[cfg(feature = "mdx")]
fn compile_hast(arena: &mut Arena<Hast>, options: Option<JsMdxOptions>) -> Result<String> {
    let opts = js_options_to_rust(options);
    let ignore = opts
        .optimize_static
        .as_ref()
        .map_or(&[][..], |config| config.ignore_elements.as_slice());
    simplify_plain_mdx_nodes(arena, ignore);
    compile_hast_arena(arena, &opts).map_err(|e| napi::Error::from_reason(e.to_string()))
}

/// Parse a JavaScript expression and return its ESTree-compatible AST as a JSON string.
/// Returns null if parsing fails. The JS layer calls JSON.parse (faster than serde_json → NAPI).
#[cfg(feature = "mdx")]
#[napi]
pub fn parse_expression(source: String) -> Option<String> {
    satteri_mdxjs::parse_expression_to_estree_json(&source)
}

/// Parse ESM (import/export statements) and return ESTree-compatible AST as JSON.
#[cfg(feature = "mdx")]
#[napi]
pub fn parse_esm(source: String) -> Option<String> {
    satteri_mdxjs::parse_esm_to_estree_json(&source)
}

/// Read the node_data JSON blob for a node. Returns null if none is set.
/// Works for both MDAST and HAST handles.
#[napi]
pub fn get_node_data(handle: AnyHandle, node_id: u32) -> Option<String> {
    let bytes = match handle {
        Either::A(h) => h.lock().ok()?.get_node_data(node_id)?.to_vec(),
        Either::B(h) => h.lock().ok()?.get_node_data(node_id)?.to_vec(),
    };
    String::from_utf8(bytes).ok()
}

/// Collect the concatenated text content of a HAST node and all its descendants.
/// Walks entirely in Rust, no per-child NAPI round-trips.
#[napi]
pub fn text_content_handle(handle: &HastHandle, node_id: u32) -> Result<String> {
    let arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    Ok(satteri_ast::hast::text_content(&arena, node_id))
}

/// Read the tag name of one HAST element, without serializing the arena.
/// Returns null when the node is not an element.
#[napi]
pub fn element_tag_name_handle(handle: &HastHandle, node_id: u32) -> Result<Option<String>> {
    let arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    Ok(satteri_ast::hast::element_tag_name(&arena, node_id).map(str::to_owned))
}

/// Options for `mdast_text_content_handle`, matching `mdast-util-to-string`.
#[napi(object)]
pub struct JsTextContentOptions {
    /// Include `alt` text from image nodes. Default: true.
    pub include_image_alt: Option<bool>,
    /// Include `value` from HTML nodes. Default: true.
    pub include_html: Option<bool>,
}

/// Collect the concatenated text content of an MDAST node and all its descendants.
/// Mirrors `mdast-util-to-string`: collects value from text nodes, alt from images.
#[napi]
pub fn mdast_text_content_handle(
    handle: &MdastHandle,
    node_id: u32,
    options: Option<JsTextContentOptions>,
) -> Result<String> {
    let arena = handle
        .lock()
        .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
    let opts = satteri_ast::mdast::TextContentOptions {
        include_image_alt: options
            .as_ref()
            .and_then(|o| o.include_image_alt)
            .unwrap_or(true),
        include_html: options
            .as_ref()
            .and_then(|o| o.include_html)
            .unwrap_or(true),
    };
    Ok(satteri_ast::mdast::text_content_with_options(
        &arena, node_id, &opts,
    ))
}

/// Empty a handle's arena into the thread-local pool; the handle stays valid
/// (subsequent calls are no-ops or return empty results).
#[napi]
pub fn drop_handle(handle: AnyHandle) -> Result<()> {
    match handle {
        Either::A(h) => {
            let mut arena = h
                .lock()
                .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
            let owned = take(&mut *arena);
            drop(arena);
            release_mdast_arena(owned);
        }
        Either::B(h) => {
            let mut arena = h
                .lock()
                .map_err(|e| napi::Error::from_reason(format!("lock: {e}")))?;
            let owned = take(&mut *arena);
            drop(arena);
            release_hast_arena(owned);
        }
    }
    Ok(())
}

#[cfg(test)]
mod pool_tests {
    use super::*;

    #[test]
    fn zero_capacity_arenas_are_not_pooled() {
        MDAST_ARENA_POOL.with(|pool| pool.borrow_mut().clear());
        release_mdast_arena(Arena::<Mdast>::new(String::new()));
        assert_eq!(MDAST_ARENA_POOL.with(|p| p.borrow().len()), 0);

        let mut grown = Arena::<Mdast>::new(String::new());
        grown.nodes.reserve(64);
        release_mdast_arena(grown);
        assert_eq!(MDAST_ARENA_POOL.with(|p| p.borrow().len()), 1);
        assert!(acquire_mdast_arena().nodes.capacity() >= 64);
    }

    #[test]
    fn retained_bytes_counts_node_data_and_utf16_offsets() {
        let mut arena = Arena::<Mdast>::new(String::new());
        let base = arena.retained_bytes();
        arena.node_data.insert(0, vec![0u8; 4096]);
        arena.utf16_offsets.reserve(512);
        assert!(arena.retained_bytes() >= base + 4096 + 512 * 8);
    }
}

#[cfg(test)]
mod document_pool_tests {
    use satteri_ast::mdast_to_html;
    use satteri_parser::DEFAULT_OPTIONS;

    use super::*;

    #[test]
    fn nested_document_use_preserves_the_outer_source() {
        MDAST_ARENA_POOL.with(|pool| pool.borrow_mut().clear());
        let options = DEFAULT_OPTIONS;
        let rendered = with_source_document("**outer**", options, |outer, _| {
            let nested = with_source_document("inner 雪", options, |inner, _| {
                Ok::<_, ()>(mdast_to_html(inner))
            })?;
            assert_eq!(nested, "<p>inner 雪</p>\n");
            Ok::<_, ()>(mdast_to_html(outer))
        })
        .unwrap();
        assert_eq!(rendered, "<p><strong>outer</strong></p>\n");
        assert!(MDAST_ARENA_POOL.with(|pool| !pool.borrow().is_empty()));
    }

    #[test]
    fn direct_and_owned_parses_share_storage_without_stale_state() {
        MDAST_ARENA_POOL.with(|pool| pool.borrow_mut().clear());
        let options = DEFAULT_OPTIONS;
        let (mut old, _) = parse_owned("**old**", options, Positions::Track, None);
        old.set_node_data(0, br#"{"hName":"aside"}"#.to_vec());
        old.mdx = true;
        release_mdast_arena(old);

        let rendered = with_source_document("new 雪", options, |document, _| {
            assert!(document.node_data.is_empty());
            assert!(!document.mdx);
            Ok::<_, ()>(mdast_to_html(document))
        })
        .unwrap();
        assert_eq!(rendered, "<p>new 雪</p>\n");

        let (owned, errors) = parse_owned(
            "next α",
            options,
            Positions::Track,
            Some(acquire_mdast_arena()),
        );
        assert!(errors.is_empty());
        assert_eq!(owned.source(), "next α");
        assert_eq!(mdast_to_html(&owned), "<p>next α</p>\n");
    }

    #[test]
    fn document_errors_do_not_recycle_storage() {
        MDAST_ARENA_POOL.with(|pool| pool.borrow_mut().clear());
        let error = with_source_document("discard", DEFAULT_OPTIONS, |_, _| {
            Err::<(), _>("test failure")
        });
        assert_eq!(error, Err("test failure"));
        assert!(MDAST_ARENA_POOL.with(|pool| pool.borrow().is_empty()));
    }

    #[test]
    fn oversized_documents_are_dropped_but_small_ones_are_recycled() {
        MDAST_ARENA_POOL.with(|pool| pool.borrow_mut().clear());
        let options = DEFAULT_OPTIONS;
        // Text borrows from the source, so only node storage can outgrow the limit.
        let source = "a\n\n".repeat(ARENA_POOL_MAX_RETAINED_BYTES / 16);
        with_source_document(&source, options, |doc, _| {
            assert!(doc.retained_bytes() > ARENA_POOL_MAX_RETAINED_BYTES);
            Ok::<_, ()>(())
        })
        .unwrap();
        assert!(MDAST_ARENA_POOL.with(|pool| pool.borrow().is_empty()));
        with_source_document("tiny", options, |doc, _| {
            assert_eq!(mdast_to_html(doc), "<p>tiny</p>\n");
            Ok::<_, ()>(())
        })
        .unwrap();
        assert!(MDAST_ARENA_POOL.with(|pool| !pool.borrow().is_empty()));
    }
}

#[cfg(test)]
mod output_encoding_tests {
    use super::*;

    #[test]
    fn utf16_units_match_std_across_ascii_block_edges() {
        let fills = [
            "",
            "a",
            "fifteen bytes!!",
            "sixteen bytes!!!",
            "seventeen bytes!!",
        ];
        let chars = ["é", "→", "日本語", "😀", "\u{10FFFF}", "<p>"];
        for lead in fills {
            for c in chars {
                for tail in fills {
                    let text = format!("{lead}{c}{tail}{c}{lead}{lead}");
                    let expected: Vec<u16> = text.encode_utf16().collect();
                    assert_eq!(utf16_units(&text), expected, "{text:?}");
                }
            }
        }
    }
}
