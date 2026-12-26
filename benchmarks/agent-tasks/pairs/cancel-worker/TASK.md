# Stop a worker early

A worker of the module `pool` does its jobs one after the other, next to the program that started it. `pool.cancel` should stop it early, but today the worker still does all jobs that wait. Repair it:

- After `cancel`, the worker starts no other job. The job that it does at that moment ends normally and counts as done.
- The type `Summary` gets one more field, the number `left`: how many jobs the worker had and did not start. It is 0 when all jobs are done, also when `cancel` came after the last one.
- `at_end` is called exactly once for each worker, after its last job and before `wait` returns, also after `cancel`.
- `cancel` also ends a worker that waits for a job.
- `summary.text` shows both parts: `done [1 2], left 2`.
