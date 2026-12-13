const CONSTANTS = new Uint32Array(64);
const START = new Uint32Array(8);
const isPrime = (number) => {
  for (let factor = 2; factor * factor <= number; factor++) {
    if (number % factor === 0) return false;
  }
  return true;
};
for (let number = 2, count = 0; count < 64; number++) {
  if (!isPrime(number)) continue;
  const fraction = (root) => (root - Math.floor(root)) * 2 ** 32;
  if (count < 8) START[count] = fraction(number ** (1 / 2));
  CONSTANTS[count++] = fraction(number ** (1 / 3));
}

const words = new Uint32Array(64);
const turn = (value, by) => (value >>> by) | (value << (32 - by));

const compress = (state, block) => {
  for (let at = 0; at < 16; at++) words[at] = block[at];
  for (let at = 16; at < 64; at++) {
    const early = words[at - 15];
    const late = words[at - 2];
    words[at] =
      words[at - 16] +
      (turn(early, 7) ^ turn(early, 18) ^ (early >>> 3)) +
      words[at - 7] +
      (turn(late, 17) ^ turn(late, 19) ^ (late >>> 10));
  }
  let [a, b, c, d, e, f, g, h] = state;
  for (let at = 0; at < 64; at++) {
    const choice = (e & f) ^ (~e & g);
    const mixed = turn(e, 6) ^ turn(e, 11) ^ turn(e, 25);
    const first = (h + mixed + choice + CONSTANTS[at] + words[at]) | 0;
    const majority = (a & b) ^ (a & c) ^ (b & c);
    const second = ((turn(a, 2) ^ turn(a, 13) ^ turn(a, 22)) + majority) | 0;
    h = g;
    g = f;
    f = e;
    e = (d + first) | 0;
    d = c;
    c = b;
    b = a;
    a = (first + second) | 0;
  }
  return Uint32Array.of(
    state[0] + a, state[1] + b, state[2] + c, state[3] + d,
    state[4] + e, state[5] + f, state[6] + g, state[7] + h,
  );
};

const put = (block, text) => {
  for (let at = 0; at < text.length; at++) {
    block[at >> 2] |= text.charCodeAt(at) << (24 - (at % 4) * 8);
  }
};

/** Finds a number after the 64 letters of `work` whose hash starts with `bits` zeros. */
const solve = (work, bits) => {
  const first = new Uint32Array(16);
  put(first, work);
  const middle = compress(START, first);
  for (let counter = 0; ; counter++) {
    const text = `:${counter}`;
    const block = new Uint32Array(16);
    put(block, `${text}\x80`);
    block[15] = (64 + text.length) * 8;
    if (Math.clz32(compress(middle, block)[0]) >= bits) return counter;
  }
};

self.onmessage = ({ data: { work, bits } }) => self.postMessage(solve(work, bits));
