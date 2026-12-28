use std::fmt::Debug;
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

#[repr(C)]
struct Input {
    data: *const u8,
    len: i64,
    capacity: i64,
}

type Kernel<T> = unsafe extern "C" fn(&Input, T) -> T;
const LABELS: [&str; 4] = ["scalar", "block", "suffix", "rust"];
const LENGTHS: [usize; 11] = [0, 1, 15, 16, 17, 31, 32, 33, 257, 4096, 65539];
const PATTERNS: [&str; 4] = ["zeros", "small", "spikes", "edge"];
static STEPS: AtomicUsize = AtomicUsize::new(0);
static TRACE: AtomicBool = AtomicBool::new(false);

extern "C" {
    fn process_ns() -> u64;
}

// The count build calls this immediately before each checked addition.
#[no_mangle]
pub extern "C" fn checked_step(index: i64) {
    STEPS.fetch_add(1, Relaxed);
    if TRACE.load(Relaxed) {
        eprintln!("step {index}");
    }
}

fn narrow<T: TryFrom<i128>>(value: i128) -> T {
    T::try_from(value)
        .ok()
        .expect("prefix outside element range")
}

fn header<T>(xs: &[T]) -> Input {
    Input {
        data: xs.as_ptr().cast(),
        len: xs.len() as i64,
        capacity: xs.len() as i64,
    }
}

fn input(n: usize, pattern: &str, signed: bool, max: i128) -> (i128, Vec<i128>) {
    let initial = if pattern == "edge" { max - 1 } else { 0 };
    let mut xs = vec![0; n];
    match pattern {
        "zeros" => (),
        "small" if signed => {
            for (i, x) in xs.iter_mut().enumerate() {
                *x = [1, -1, -2, 2, -1, 1, 0][i % 7];
            }
        }
        "small" => {
            // Up to 31 increments even in the longest UInt8 input.
            for x in xs.iter_mut().step_by(n.div_ceil(31).max(1)) {
                *x = 1;
            }
        }
        "spikes" if signed => {
            for pair in xs.chunks_mut(144) {
                pair[0] = max;
                if pair.len() > 1 {
                    pair[1] = -max;
                }
            }
        }
        "spikes" if n != 0 => xs[0] = max,
        "spikes" => (),
        "edge" if signed => {
            for (i, x) in xs.iter_mut().enumerate() {
                *x = if i % 2 == 0 { 1 } else { -1 };
            }
        }
        "edge" if n != 0 => xs[n - 1] = 1,
        "edge" => (),
        _ => unreachable!(),
    }
    (initial, xs)
}

fn run<T>(name: &str, max: i128, functions: [Kernel<T>; 4], args: &[String])
where
    T: TryFrom<i128> + Into<i128> + Copy + Debug + Eq,
{
    if args[1] == "case" {
        if args[2] != name {
            return;
        }
        let which = LABELS.iter().position(|&s| s == args[3]).unwrap();
        let values: Vec<T> = args[4..]
            .iter()
            .map(|arg| narrow(arg.parse().unwrap()))
            .collect();
        TRACE.store(true, Relaxed);
        // Each declaration below uses the element type of the supplied slice.
        let result = unsafe { functions[which](&header(&values[1..]), values[0]) };
        println!("{result:?}");
        return;
    }

    for n in LENGTHS {
        for pattern in PATTERNS {
            let (initial, values) = input(n, pattern, name.starts_with('i'), max);
            let expected: T = values
                .iter()
                .fold(narrow(initial), |total: T, x| narrow(total.into() + x));
            let xs: Vec<T> = values.into_iter().map(narrow).collect();
            let view = header(&xs);
            let initial: T = narrow(initial);
            if args[1] == "counts" {
                for i in 0..3 {
                    STEPS.store(0, Relaxed);
                    assert_eq!(unsafe { functions[i](&view, initial) }, expected);
                    let count = STEPS.load(Relaxed);
                    assert!(count <= n);
                    assert!(i != 0 || count == n);
                    println!("{name},{n},{pattern},{},{count},{expected:?}", LABELS[i]);
                }
                continue;
            }

            // Rotate the order. The same number of calls and a checked
            // answer for each call keep the driver overhead comparable.
            let calls = (1_048_576 / n.max(1)).clamp(16, 131_072);
            for round in 0..=11 {
                for position in 0..4 {
                    let which = (position + round) % 4;
                    let kernel = functions[which];
                    let before = unsafe { process_ns() };
                    for _ in 0..calls {
                        let value = unsafe { kernel(black_box(&view), black_box(initial)) };
                        assert_eq!(value, expected);
                    }
                    let cpu = unsafe { process_ns() } - before;
                    assert!(cpu > 0);
                    println!(
                        "{name},{n},{pattern},{round},{},{calls},{cpu},{expected:?}",
                        LABELS[which]
                    );
                }
            }
        }
    }
}

macro_rules! measure {
    ($args:expr, $ty:ty, $scalar:ident, $block:ident, $suffix:ident, $rust:ident) => {{
        extern "C" {
            fn $scalar(input: &Input, initial: $ty) -> $ty;
            fn $block(input: &Input, initial: $ty) -> $ty;
            fn $suffix(input: &Input, initial: $ty) -> $ty;
            fn $rust(input: &Input, initial: $ty) -> $ty;
        }
        run::<$ty>(
            stringify!($ty),
            <$ty>::MAX as i128,
            [$scalar, $block, $suffix, $rust],
            $args,
        );
    }};
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    match args[1].as_str() {
        "timing" => println!("type,length,pattern,round,mode,calls,cpu_ns,answer"),
        "counts" => println!("type,length,pattern,mode,checked_steps,answer"),
        "case" => (),
        _ => panic!("use timing, counts or case"),
    }
    measure!(
        &args,
        i8,
        aic_scalar_i8,
        aic_block_i8,
        aic_suffix_i8,
        rust_i8
    );
    measure!(
        &args,
        u8,
        aic_scalar_u8,
        aic_block_u8,
        aic_suffix_u8,
        rust_u8
    );
    measure!(
        &args,
        i16,
        aic_scalar_i16,
        aic_block_i16,
        aic_suffix_i16,
        rust_i16
    );
    measure!(
        &args,
        u16,
        aic_scalar_u16,
        aic_block_u16,
        aic_suffix_u16,
        rust_u16
    );
    measure!(
        &args,
        i32,
        aic_scalar_i32,
        aic_block_i32,
        aic_suffix_i32,
        rust_i32
    );
    measure!(
        &args,
        u32,
        aic_scalar_u32,
        aic_block_u32,
        aic_suffix_u32,
        rust_u32
    );
    measure!(
        &args,
        i64,
        aic_scalar_i64,
        aic_block_i64,
        aic_suffix_i64,
        rust_i64
    );
    measure!(
        &args,
        u64,
        aic_scalar_u64,
        aic_block_u64,
        aic_suffix_u64,
        rust_u64
    );
}
