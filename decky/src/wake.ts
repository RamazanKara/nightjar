/** A PC that was asked to wake, and how long it is asked after. */
export type Waking = { id: string; until: number };

/**
 * The wake that goes on after one more answer, as a new object so that the next ask is timed; null
 * ends it. `hosts` is null when asking failed: that counts against the limit too.
 */
export function stillWaking(
  wake: Waking | null,
  now: number,
  hosts: { id: string; state: string }[] | null,
): Waking | null {
  if (!wake || now >= wake.until) {
    return null;
  }
  const up = hosts !== null && !hosts.some((host) => host.id === wake.id && host.state === "away");
  return up ? null : { ...wake };
}
