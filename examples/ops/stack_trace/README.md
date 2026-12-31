# Stack trace and debugger

A program of two files that panics on purpose, because it asks for a shelf that does not
exist.

## The trace

```bash
liyana build examples/ops/stack_trace/src/main.aic --debug-info -o stack_trace
LIYANA_BACKTRACE=1 ./stack_trace
```

Below each call that is in a `.aic` file, the trace names the file, the line and the
column:

```text
Liyana panic at src/shop/stock.aic:16:5: index_out_of_bounds{op:index}: index is out of bounds
stack backtrace:
  ...
  2: 2   stack_trace                         0x0000000104fe4fcb aic_price_at + 239
      at src/shop/stock.aic:16:5
  3: 3   stack_trace                         0x0000000104fe4d73 aic_reduced + 59
      at src/main.aic:11:17
  4: 4   stack_trace                         0x0000000104fe488f aic_main + 303
      at src/main.aic:21:17
  ...
```

On macOS the lines are in `stack_trace.dSYM`. Keep it next to the program.

## The variables

```bash
lldb ./stack_trace
```

```text
(lldb) breakpoint set --file main.aic --line 12
(lldb) run
(lldb) frame variable
(Vec[Item]) items = {
  ptr = 0x000000010066d8c0
  len = 2
  cap = 2
}
(long) shelf = 1
(Discount) discount = (variant = Percent, Percent = 20, Fixed = 0)
(long) price = 65
(lldb) print items.ptr[1]
(Item) {
  name = (ptr = "chair", len = 5, cap = 5)
  price = 65
}
```

In gdb, the commands are `break main.aic:12`, `run`, `info args`, `info locals` and
`print items.ptr[1]`. See [Debugging](../../../docs/debugging.md).
