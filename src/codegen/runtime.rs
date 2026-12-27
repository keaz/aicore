pub(super) fn runtime_c_source() -> &'static str {
    concat!(
        include_str!("runtime/part01.c"),
        include_str!("runtime/part02.c"),
        include_str!("runtime/part03.c"),
        include_str!("runtime/part04.c"),
        include_str!("runtime/trace_lines.c"),
        include_str!("runtime/part05.c"),
        include_str!("runtime/json_path.c"),
        include_str!("runtime/json_read.c"),
        include_str!("runtime/small_blocks.c")
    )
}
