// Build with -C overflow-checks=yes. The same driver supplies every backend
// with immutable vectors, the same initial accumulator and the same values.
#[repr(C)]
pub struct Input {
    pub data: *const u8,
    pub len: i64,
    pub capacity: i64,
}

macro_rules! kernel {
    ($name:ident, $ty:ty) => {
        /// # Safety
        /// The caller holds a slice of valid elements of this width throughout the call.
        #[no_mangle]
        pub unsafe extern "C" fn $name(input: &Input, initial: $ty) -> $ty {
            let xs: &[$ty] =
                unsafe { std::slice::from_raw_parts(input.data.cast::<$ty>(), input.len as usize) };
            let mut total = initial;
            for &value in xs {
                total += value;
            }
            total
        }
    };
}

kernel!(rust_i8, i8);
kernel!(rust_u8, u8);
kernel!(rust_i16, i16);
kernel!(rust_u16, u16);
kernel!(rust_i32, i32);
kernel!(rust_u32, u32);
kernel!(rust_i64, i64);
kernel!(rust_u64, u64);
