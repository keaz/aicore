# Two workers, one shop

Use a disposable copy of
[the shop fixture](https://github.com/keaz/aicore/tree/main/examples/e7/session_team) to practise.
A price change transfers one cent per order of two or more units to tax. The combined total must
stay the same. Use distinct worker connections and a fresh shop with no schedule.

These are MCP `tools/call` parameter objects grouped into lists for readability. Send each call
individually on the stated connection. Substitute the values named with `$` from the current run.
The sample delivery IDs are for one run only.

## Price worker

```json
[
  {"name":"liyana_status","arguments":{}},
  {"name":"liyana_view","arguments":{}},
  {"name":"liyana_tasks","arguments":{}},
  {"name":"liyana_reserve","arguments":{"selectors":["function shop.math.price"],"delivery":"price-hold"}},
  {"name":"liyana_read","arguments":{"paths":["src/math.liy"],"tree":"$base"}}
]
```

Verify the managed session first. Use `view.draft.tree` for `$base`. In the returned
`contents["src/math.liy"]` change only the expression `2 * units` in `price` to
`if units >= 2 { 2 * units - 1 } else { 2 * units }`. Use the entire updated file as `$source`.
Use the returned `edit.draft.tree` as `$saved`. Bind `$format` to the formatter’s `run` ID. Poll
`liyana_result` with a time limit until `state` is `formatted`. Stop on failure. Use the new
`view.draft.tree` as `$formatted`.

```json
[
  {"name":"liyana_edit","arguments":{"path":"src/math.liy","tree":"$base","content":"$source","delivery":"price-save"}},
  {"name":"liyana_format","arguments":{"path":"src/math.liy","tree":"$saved","delivery":"price-format"}},
  {"name":"liyana_result","arguments":{"run":"$format"}},
  {"name":"liyana_view","arguments":{}},
  {"name":"liyana_propose","arguments":{"tree":"$formatted","delivery":"price-propose"}}
]
```

Check that the formatted diff changes only `price`. The compact expression above needs formatting
before a declaration-level proposal. If you get `file_review_required`, inspect the difference and
correct the draft. Do not widen the reservation automatically. Send the `proposal` ID to the
integrator. If the save reply is lost, call `liyana_request_status` with
`{"delivery":"price-save"}` before proceeding.

## Tax worker

Repeat on your own connection with `function shop.math.tax` and new delivery IDs. Read from your
own tree on the same base revision. Change only the final `units` expression of `tax` to
`if units >= 2 { units + 1 } else { units }`. Keep the original `price` in your copy. Format and
propose from your own updated tree. A second claim on `price` must be refused.

## Integrator and reviewer

Use the two proposal IDs as `$price` and `$tax`. The integrator runs `liyana_validate` and
`liyana_wait`. Bind `$run` to the returned run ID. Once it passes, the independent reviewer uses
`liyana_review` with that ID on the reviewer connection.

```json
[
  {"name":"liyana_validate","arguments":{"proposals":["$price","$tax"],"required":["cart_total"],"delivery":"cart-check"}},
  {"name":"liyana_wait","arguments":{"run":"$run","timeout_ms":30000}},
  {"name":"liyana_review","arguments":{"run":"$run"}}
]
```

If the wait returns early, poll `liyana_result`. Review only the finished combined run. Check that
both declarations changed, the test is unchanged and `total(2)` is still 6. Validating either
proposal alone should fail `cart_total` with `test_failed`. Both together must pass. Stop before
approval unless separately authorized to proceed through
[review and publication](coordination.md#combine-work-and-publish).
