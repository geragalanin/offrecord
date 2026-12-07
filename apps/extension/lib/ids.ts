const ALPHABET = "0123456789abcdefghjkmnpqrstvwxyz";

/** A lowercase ULID: sortable by time, safe as a directory name. */
export function newSessionId(now = Date.now()): string {
  let time = "";
  let t = now;
  for (let i = 0; i < 10; i++) {
    time = ALPHABET.charAt(t % 32) + time;
    t = Math.floor(t / 32);
  }
  const random = crypto.getRandomValues(new Uint8Array(16));
  let rand = "";
  for (const byte of random) rand += ALPHABET.charAt(byte % 32);
  return time + rand;
}
