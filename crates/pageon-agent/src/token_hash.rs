pub const SIZE: usize = 1 << 19;

// FNV-1a. Only the fixed, checked vocabulary populates the table.
pub fn slot(bytes: &[u8]) -> usize {
    bytes.iter().fold(0xcbf29ce484222325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    }) as usize
        % SIZE
}
