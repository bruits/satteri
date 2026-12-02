use fearless_simd::{Level, Simd, dispatch, prelude::*, u8x16};

#[inline(always)]
fn candidate_bits<S: Simd>(simd: S, chunk: &[u8]) -> u64 {
    let v = u8x16::from_slice(simd, chunk);
    let eq = |b: u8| v.simd_eq(u8x16::splat(simd, b));
    let bracket_to_backtick = (v - u8x16::splat(simd, b'['))
        .max(u8x16::splat(simd, b'`' - b'['))
        .simd_eq(u8x16::splat(simd, b'`' - b'['));
    // `$` and `&` differ only in bit 1, so one compare finds both.
    let dollar_or_amp = (v | u8x16::splat(simd, b'$' ^ b'&')).simd_eq(u8x16::splat(simd, b'&'));
    let found = eq(b'!')
        | dollar_or_amp
        | eq(b'*')
        | eq(b'.')
        | eq(b':')
        | eq(b'<')
        | eq(b'@')
        | eq(b'~')
        | eq(b'\n')
        | eq(b'\r')
        | bracket_to_backtick;
    found.to_bitmask()
}

#[inline(always)]
fn mdx_candidate_bits<S: Simd>(simd: S, chunk: &[u8]) -> u64 {
    let brace = u8x16::from_slice(simd, chunk).simd_eq(u8x16::splat(simd, b'{'));
    candidate_bits(simd, chunk) | brace.to_bitmask()
}

#[inline(always)]
fn newline_bits<S: Simd>(simd: S, chunk: &[u8]) -> u64 {
    u8x16::from_slice(simd, chunk)
        .simd_eq(u8x16::splat(simd, b'\n'))
        .to_bitmask()
}

/// `bytes` must be at least 16 long; a partial last chunk is read as the final 16 bytes and shifted.
#[inline(always)]
fn mask64<S: Simd>(simd: S, bytes: &[u8], start: usize, bits: impl Fn(S, &[u8]) -> u64) -> u64 {
    let mut mask = 0u64;
    for k in 0..4 {
        let off = start + 16 * k;
        if off + 16 <= bytes.len() {
            mask |= bits(simd, &bytes[off..off + 16]) << (16 * k);
        } else {
            if off < bytes.len() {
                let last = bytes.len() - 16;
                mask |= (bits(simd, &bytes[last..]) >> (off - last)) << (16 * k);
            }
            break;
        }
    }
    mask
}

/// False where the baseline has no vector unit (e.g. wasm without simd128), where scalar scans win.
#[inline(always)]
pub(crate) fn enabled() -> bool {
    !Level::baseline().is_fallback()
}

#[inline(always)]
pub(crate) fn candidates64(bytes: &[u8], start: usize) -> u64 {
    dispatch!(Level::baseline(), simd => mask64(simd, bytes, start, candidate_bits))
}

#[inline(always)]
pub(crate) fn mdx_candidates64(bytes: &[u8], start: usize) -> u64 {
    dispatch!(Level::baseline(), simd => mask64(simd, bytes, start, mdx_candidate_bits))
}

#[inline(always)]
pub(crate) fn newlines64(block: &[u8; 64]) -> u64 {
    dispatch!(Level::baseline(), simd => mask64(simd, block, 0, newline_bits))
}
