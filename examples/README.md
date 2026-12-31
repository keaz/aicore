# Examples Index

This tree mixes onboarding examples, runnable subsystem demos, negative fixtures, and protocol/test inputs. Start with the curated tours, then move into the subsystem directories.

## Start with these

- `core/core_language_tour.aic` - broad syntax and type-system tour
- `core/traits_and_dispatch_tour.aic` - traits, impls, and dispatch patterns
- `core/core_traits.aic` - `==` on structs and enums, and `impl`s of `Ord`, `Display`, `Debug`, `Eq`, `Hash` and `Clone`; `core/core_traits_invalid.aic` shows the errors
- `core/constant_memory.aic` - a long-running loop over strings, vectors, structs and closures in constant memory
- `core/user_effects/` - a project that declares the effects `db` and `audit` in two modules; `main_invalid.aic` shows the errors
- `core/capability_clause.aic` - a function that opens a file has `capabilities { fs }`, and one that reads an open file does not; `core/capability_clause_invalid.aic` shows the errors
- `core/borrowed_parameters.aic` - functions that only read their parameters, called in a long loop, next to functions that take them
- `core/borrowing_loops.aic` - loops, patterns, names and closures that only read a value, next to those that keep a part of it
- `core/await_in_expressions.aic` - `await` next to another `await`, in a struct and list literal and in the text of a string, and a `match` whose arms all return
- `core/short_circuit.aic` - `&&` and `||` that skip their right side: an index that exists, a divisor that is not zero, a check that is not needed, and a right side that returns
- `core/match_guard_assigns.aic` - guards that assign the matched variable, and what a guard may change in a value with a `drop` method
- `core/take_from_vec.aic` - takes values with one owner out of a vector with `vec.take_at` and `vec.swap_remove`, and a queue that gives its room back
- `core/try_reserve.aic` - asks for the room of a vector with a length from outside, and gets an error when there is no memory for it
- `core/deep_recursion.aic` - a recursion through a tree with 200,000 levels, in a task with a stack of 256 MiB, and sizes that are an error
- `core/reserve_before_loop.aic` - a loop that fills a list, without and with the statement that the ownership report writes for it
- `core/names_keep_their_value.aic` - names whose source changes in a guard, a loop or an assignment while they are still used
- `core/handle_ownership.aic` - who owns and closes a resource handle through calls, fields, branches, loops and closures; `core/handle_ownership_invalid.aic` shows the errors
- `core/drop_single_owner.aic` - when `drop` runs for a value that is borrowed, moved into a function or moved on one branch; `core/drop_single_owner_invalid.aic` shows the errors
- `verify/must_end.aic` - a transaction that every path has to commit or roll back, `#[must_end(commit, rollback)]`; `verify/must_end_invalid.aic` shows each way to lose one, and `verify/must_end_list_invalid.aic` wrong attributes
- `verify/std_clauses.aic` - functions of `std` that cannot use each argument, such as `string.repeat` with a count below 0, and how a program checks the number before; `verify/std_clauses_invalid.aic` shows the calls that `liyana check` refuses
- `verify/no_panic.aic` - functions marked `#[no_panic]`, whose calls never panic; `verify/no_panic_invalid.aic` shows the way from a function to the place that can panic
- `verify/forged_handles_invalid.aic` - the ways to make a file, a socket or a longer vector by hand, and the error of each: only `std` makes a handle
- `verify/conn_states.aic` - a connection with its state in the type, `Conn[Open]`, so `send` before `login` does not compile; `verify/conn_states_invalid.aic` calls in the wrong state, and `verify/conn_protocol_invalid.aic` uses a connection after its end or never closes it
- `core/drop_on_panic.aic` - a panic in a task: `drop` runs for everything that the task owns, `join_value` returns `Panic`, and the program goes on
- `core/catch_panic.aic` - `panic.catch` runs a closure and returns the message of its panic, and `clear_panic` opens a lock that a panic marked; `core/catch_panic_invalid.aic` and `core/catch_panic_reference_invalid.aic` show the errors
- `core/catch_many_panics.aic` - 10,000 panics in one program that leave no memory behind
- `core/empty_place_after_panic.aic` - a panic between taking a value out of a locked place and giving it the new one; `clear_panic` and a new value make the lock usable again
- `core/ownership_shares.aic` - what a function borrows and takes, and where a value gets a second owner (`liyana check --report-shares`)
- `core/hidden_copies.aic` - a loop that copies the whole text in each turn, although `liyana check --report-shares` finds nothing, and the same loop without the copies
- `core/costs_of_calls/` - which functions ask for memory, counted together with the functions that they call: in another module, through a function value and in a recursion
- `core/ownership_report.aic` - what each function can cost, as `liyana check --report-ownership` says it: nothing, new memory, or a copy because of a second owner
- `e7/ownership_diff_v1.aic` and `e7/ownership_diff_v2.aic` - two versions with the same result and other costs; `e7/ownership_diff.txt` has what `liyana diff --ownership` says about them
- `e7/ownership_diff_closures_v1.aic` and `e7/ownership_diff_closures_v2.aic` - two closures on one line whose bodies change places; `e7/ownership_diff_closures.txt` names the one that costs more
- `e7/behavior_diff_v1.aic` and `e7/behavior_diff_v2.aic` - two versions, and one function of the second returns something else; `e7/behavior_diff.txt` has what `liyana diff --behavior` says about them
- `e7/review/` - a change with a new variant, a weaker contract and an assertion that is gone; `review.txt` has what `liyana review` says about it, and `README.md` how to try it
- `e7/bug_fix/` - a calculator without `*` and its repair with two tests, of which only one fails before the repair; `review.txt` has what `liyana review --bug-fix` says
- `e7/ownership_patch/` and `agent/check_costs_of_patch.py` - an agent applies a patch that keeps the result and costs more, finds the place from the fields of the answers, and checks the repair; `costs.txt` has what the script prints
- `core/no_share.aic` - functions marked `#[no_share]`, which the compiler refuses when a value needs a second owner; `core/no_share_invalid.aic` shows the error
- `core/batch_size.aic` - named arguments, exhaustive matching, a bounded result and a heap allocation restriction for a worker queue
- [`verify/batch_size_progress.aic`](verify/batch_size_progress.aic) - a second `ensures` clause requires a worker to take at least one job when work is waiting. Run `liyana run examples/verify/batch_size_progress.aic` from the repository root to see 16, 40, 0, 8 and 3.
- [`verify/queue.aic`](verify/queue.aic) - a queue with a capacity invariant. The `take` method uses `requires` and `old(self.pending)` to specify the change. Run `liyana run examples/verify/queue.aic` to see 24 jobs left after taking 16 from 40.
- [`agent/check_queue_contracts.py`](agent/check_queue_contracts.py) - run `python3 examples/agent/check_queue_contracts.py` with `liyana` on your path. It checks the outputs and reproduces the compiler and runtime failures in temporary copies.
- `core/parcel_quote.aic` - propagate a claim for review with `Result` and `?` before calculating a price
- `core/no_alloc.aic` - functions marked `#[no_alloc]`, which never ask for heap memory, also not in the functions that they call; `core/no_alloc_invalid.aic` shows the errors, with the calls that lead to the memory
- `core/cost_promises.aic` - functions marked `#[no_copy]` and `#[no_rc]`, alone and together with `#[no_alloc]`; `core/cost_promises_invalid.aic` shows the errors
- `core/drop_target_invalid.aic` - types that cannot have a `drop` method, and the struct to use in place of them
- `core/box_list.aic`, `core/box_tree.aic`, `core/box_expression_ast.aic` - recursive types through `Box` and `Vec`: a list with a million cells, a search tree, and an expression language with nested patterns and JSON
- `core/box_map_in_place.aic` - a list and a tree that change without a new `Box` for each cell, and a second owner that sees no change
- `core/references.aic` - functions that change a value of their caller through a `RefMut`, borrows that end at the last use, and closures with a reference; `core/references_invalid.aic` shows the errors
- `core/contracts_with_references.aic` - contracts that read a value behind a `RefMut` without changing it
- `core/change_behind_reference.aic` - statements that make the new value of a place behind a `RefMut` from the old one, for maps, options, vectors and types with a `drop` method
- `core/changed_parameter.aic` - functions that change a value with a `drop` method or a lock guard, and who ends the value then; `core/changed_parameter_invalid.aic` shows the errors
- `core/update_element.aic` - `v[i] = change(v[i])` in `#[no_share]` functions: the old element moves into the new one, for elements, their parts and generic code
- `core/loop_over_parts.aic` - loops over the parts of a text that make one part at a time, one that ends early, and one that changes the variable with the text
- `core/growing_text.aic` - texts that grow in a loop with `+`, `+=` and an f-string, in a variable, a field and behind a `RefMut`, and a copy that stays as it was
- `core/element_references.aic` - references to elements of a `Vec` that changes in a loop, is in a shared box, or has maps and values with a `drop` method as elements
- `core/explicit_drop_invalid.aic` - calls of a `drop` method, which only the owner of a value may run
- `core/moved_by_call_invalid.aic` - a value that is used after a call took it over, with the line in the called function that keeps it
- `core/equal_method_names/` - two traits with a method `text` for one type, and how a bound says which one runs; `main_invalid.aic` shows the ambiguous call
- `core/branch_integer_types.aic` - paths of `if`, `match` and `loop` with integers of different types, which meet in the widest one
- `core/enum_without_variants.aic` - an enum without values as the error type of an operation that cannot fail, and `match` without arms
- `core/number_literal_types.aic` - number literals that take the type of their context or of the value beside them; `core/number_literal_out_of_range_invalid.aic` shows one that does not fit
- `core/unused_result.aic` - a new value goes back into its variable, a field or a `RefMut`, and each `Result` is returned, handled, or ignored on purpose; `core/unused_result_invalid.aic` shows the errors `E6008` and `E6009`
- `core/async_trait_methods.aic` - async trait methods through generic and dyn dispatch
- `io/async_nested_futures.aic` - nested async futures suspending through filesystem submit awaits
- `core/effects_capabilities_patterns_tour.aic` - effects, capabilities, and pattern matching
- `data/read_values_in_a_map.aic` - reads of a map that make no owner of the value, and the ones that need one
- `data/generic_map_keys.aic` - structs and enums as keys of a map, `Vec`, closure and `dyn` values, and the order of a map; `data/generic_map_keys_invalid.aic` shows the errors
- `data/maps_in_maps.aic` - maps, sets and values with a `drop` method that a map owns; `data/maps_in_maps_invalid.aic` shows the errors
- `data/map_update.aic` - lists, texts and structs in a map that `map.update` changes in their place
- `io/scoped_directory.aic` - functions with a `Dir` or a `ReadDir` that can use the files below one directory only, and a scratch directory that goes away; `io/scoped_directory_invalid.aic` shows the errors
- `io/terminal_prompt.aic` - prints a prompt for a person at a terminal, and only the result for a pipe
- `io/tls_certificate_text.aic` - a `TlsConfig` holds the text of certificates, so only the function that reads them needs the right to use files
- `io/maps_in_threads.aic` - several tasks that create, fill, read and drop their own maps, sets and buffers at the same time
- `io/maps_between_threads.aic` - maps that go to another thread alone, and in a struct, a list, a box, a closure and another map, while the sender still uses a list from the map
- `io/shared_values.aic` - a list that goes through a channel 1,000 times without a copy, one list that eight threads read, and one list in a mutex that four threads extend; `io/lock_guard_invalid.aic` shows the error for a guard that is used after `unlock_guard`
- `io/channels_close_themselves.aic` - producers and consumers that end because the last sender goes away, a lock that `?` gives back, and 6,000 channels and locks at the same time, without a close call
- `io/sockets_close_themselves.aic` - a server that gives each stream to a task, a listener in a struct, and a client that reads until the end, without a close call; `io/socket_moved_invalid.aic` shows the error for a socket that is used after a call or a task took it
- `io/shared_listener.aic` - three tasks that accept from one listener, which an `Arc` owns, and a connection that goes to another task through a channel
- `io/shared_connection.aic` - a client whose copies use one connection in a `Mutex[Option[TcpStream]]`, with an error in the middle, a close for all copies and a client without a connection
- `io/tasks_end_by_themselves.aic` - 500 tasks whose result nobody reads, a scope that waits for its tasks, and a service that ends with the last copy of its sender, without a join or a close call
- `io/async_ops_end_themselves.aic` - 1,000 receives that go away without a wait or a cancel, data that goes back into its stream, and a file write that goes on to its end
- `io/README.md` - IO/runtime examples grouped by subsystem
- `data/README.md` - bytes, JSON, regex, and time examples

## Learning examples

- `core/` - focused language examples and the curated tour programs
- `data/` - deterministic data/text/bytes examples
- `io/` - filesystem, process, env, networking, async, and concurrency examples
- `pkg/` - packages, workspaces, registries, provenance, and FFI examples
- `e2/` and `e5/` - tutorial-aligned multi-file and beginner-friendly examples

## Diagnostic and negative fixtures

- `e3/`, `e4/`, and files named `*_invalid_*` or `*_negative_*` are mostly compile-time or verification fixtures
- `verify/` contains proof-oriented examples used by verification docs and gates
- `agent/`, `e7/`, and `test/` contain workflow/protocol fixtures rather than first-run learning material

## Useful commands

- `make examples-check` to type-check every example (files that fail on purpose are listed with their codes in `scripts/ci/example-check-failures.txt`) and the curated format and failure sets
- `make examples-run` to execute the runnable example set
- `make examples-leak-check` to run every example with leak detection; close the handles that an example opens
- `liyana check <file>` for a single example without execution
- `liyana run <file>` for a single runnable example

## Related docs

- Example workflow docs: [../docs/examples/README.md](../docs/examples/README.md)
