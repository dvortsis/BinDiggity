/** What an alert says about a failure: the message of the error, or the fallback when there is none. */
export function errorText(err: unknown, fallback: string): string {
  return err instanceof Error && err.message ? err.message : fallback;
}
