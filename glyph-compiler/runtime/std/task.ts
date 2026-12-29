// std/task — structured concurrency helpers over the JS Promise model.
//
// `all` runs a list of task thunks concurrently and joins them, returning the
// results in order. It is fail-fast (Promise.all): if one task's promise
// rejects, `all` rejects with that reason. `race` returns the first task to
// settle. Glyph tasks return values (or a `Result`), so the ordinary path
// collects every result; `all_settled` collects one outcome per task even when
// some reject, so a partial failure never loses the successes. `pool` and
// `pool_settled` are the same pair with concurrency bounded to `limit`.
//
// `detach` is the one way to start work and not wait for it. It exists because
// a sync callback (a timer, a socket event) has no other correct spelling: a
// call to an async function that nothing awaits is E0238. A detached task's
// rejection is reported on stderr, never swallowed.
//
// Cancellation: JavaScript cannot force-cancel a task that is already running,
// so a failure in `all` abandons (ignores) its siblings' results rather than
// halting their work. For cooperative cancellation, thread an AbortSignal into
// your task bodies and check it. The scope here bounds the *lifetime you await*,
// which is what makes concurrent work joinable rather than detached.

// Start one task. A plain `fn` that throws does it here, while the tasks are
// still being started, so the throw becomes that task's rejection: the tasks
// after it start all the same, and the join that is waiting on the ones before
// it still handles whatever they do. A promise is handed on as it is: one
// returned from an `async` wrapper settles a few turns later than its own, which
// would change the task `race` sees first.
function start<T>(task: () => Promise<T> | T): Promise<T> | T {
  try {
    return task();
  } catch (error: unknown) {
    return Promise.reject(error);
  }
}

export async function all<T>(
  tasks: ReadonlyArray<() => Promise<T> | T>,
): Promise<T[]> {
  return Promise.all(tasks.map((t) => start(t)));
}

export async function race<T>(
  tasks: ReadonlyArray<() => Promise<T> | T>,
): Promise<T> {
  return Promise.race(tasks.map((t) => start(t)));
}

// `pool` runs the tasks with at most `limit` in flight at once, joining their
// results in order. Unlike `all` (which starts every task immediately), a pool
// bounds concurrency, so it is the primitive for "dispatch to N destinations,
// but no more than K at a time". Fail-fast like `all`: the first task that
// rejects rejects the pool. That is a fast answer, not a stop: the other workers
// keep draining the queue in the background and their results are discarded, the
// same cancellation limit the module header describes. Use `pool_settled` when
// you want those results instead of losing them.
// A `limit` below 1 is treated as 1 (no deadlock).
export async function pool<T>(
  limit: number,
  tasks: ReadonlyArray<() => Promise<T> | T>,
): Promise<T[]> {
  const results = new Array<T>(tasks.length);
  const workers = Math.max(1, Math.min(Math.floor(limit), tasks.length || 1));
  let next = 0;
  async function run(): Promise<void> {
    while (next < tasks.length) {
      const i = next++;
      results[i] = await tasks[i]();
    }
  }
  await Promise.all(Array.from({ length: workers }, () => run()));
  return results;
}

// One task's outcome: `ok` with its value, or a failure with the thrown reason.
export type Settled<T> =
  | { readonly ok: true; readonly value: T }
  | { readonly ok: false; readonly error: unknown };

export async function all_settled<T>(
  tasks: ReadonlyArray<() => Promise<T> | T>,
): Promise<Array<Settled<T>>> {
  const results = await Promise.allSettled(tasks.map((t) => start(t)));
  return results.map((r) =>
    r.status === "fulfilled"
      ? { ok: true as const, value: r.value }
      : { ok: false as const, error: r.reason },
  );
}

// `pool` with `all_settled`'s failure behaviour: at most `limit` tasks in flight,
// one outcome per task in the order they were given, and never a rejection. A
// task that throws produces `{ ok: false, error }`, so a failure costs one
// result rather than the whole call. `pool` runs the same tasks, but a rejection
// throws away every other result it collected. This is the bounded form for
// "fan out to N endpoints and report what came back". Read the `unknown` error
// with `string.from(e)`.
// A `limit` below 1 is treated as 1 (no deadlock).
export async function pool_settled<T>(
  limit: number,
  tasks: ReadonlyArray<() => Promise<T> | T>,
): Promise<Array<Settled<T>>> {
  const results = new Array<Settled<T>>(tasks.length);
  const workers = Math.max(1, Math.min(Math.floor(limit), tasks.length || 1));
  let next = 0;
  async function run(): Promise<void> {
    while (next < tasks.length) {
      const i = next++;
      try {
        results[i] = { ok: true as const, value: await tasks[i]() };
      } catch (error: unknown) {
        results[i] = { ok: false as const, error };
      }
    }
  }
  await Promise.all(Array.from({ length: workers }, () => run()));
  return results;
}

// Start `work` now and return without waiting for it (D51). The work runs on
// its own: nothing joins it, so a failure cannot reach the caller, and it is
// reported through `console.error` as a failed detached task rather than left
// as an unhandled rejection or dropped. A `work` that throws before its first
// `await` is reported the same way, so starting it never throws either.
export function detach(work: () => Promise<void>): void {
  let started: Promise<void>;
  try {
    started = work();
  } catch (error: unknown) {
    started = Promise.reject(error);
  }
  Promise.resolve(started).catch((error: unknown) => {
    const reason =
      error instanceof Error ? (error.stack ?? error.message) : String(error);
    console.error(`std/task: a detached task failed: ${reason}`);
  });
}
