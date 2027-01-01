// One run at a time of an async job, for work whose runs must land in order.

/**
 * `job`, run one at a time: a call while it runs waits for it, and however many calls came
 * meanwhile, they share one run after it (which sees the state as it is then). Every promise
 * returned settles once a run that started after its call is done. `idle` starts nothing: it settles
 * when what was asked for so far is done.
 */
export function oneAtATime(job: () => Promise<void>): (() => Promise<void>) & { idle: () => Promise<void> } {
  let running: Promise<void> | null = null;
  let waiting: Promise<void> | null = null;
  const run = (): Promise<void> => {
    if (running) {
      const next = () => ((waiting = null), run());
      return (waiting ??= running.then(next, next));
    }
    return (running = job().finally(() => (running = null)));
  };
  return Object.assign(run, { idle: () => waiting ?? running ?? Promise.resolve() });
}

/**
 * `job`, run `wait` ms after the last `later`, with what that one gave: a save held back while its
 * subject still changes. `now` runs one that is held back at once, and settles when every run begun is done.
 */
export function heldBack<T>(wait: number, job: (given: T) => Promise<unknown>) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let held: { given: T } | null = null;
  let done: Promise<unknown> = Promise.resolve();
  const drop = () => (clearTimeout(timer), (held = null));
  const now = () => {
    const due = held;
    drop();
    if (due) done = Promise.allSettled([done, job(due.given)]);
    return done;
  };
  const later = (given: T) => {
    drop();
    held = { given };
    timer = setTimeout(now, wait);
  };
  return { later, drop, now };
}
