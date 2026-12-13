// Sends changes to the review queue of shlf.bid, like the editor in a browser does.
//
//   node suggest.mjs changes.json [--site https://shlf.bid] [--dry-run]
//
// The file follows static/edit.schema.json: {"note": "…", "edits": […]}. Covers and photos
// may name an image file next to it instead of an uploaded image. What was sent is kept in
// changes.json.sent, so that a second run only sends the rest.

import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';

const PER_BATCH = 10;
const IMAGES = ['cover', 'photo'];

const options = process.argv.slice(2);
const isDryRun = options.includes('--dry-run');
const siteAt = options.indexOf('--site');
const site = siteAt < 0 ? 'https://shlf.bid' : options[siteAt + 1];
const [file] = options;
if (!file || file.startsWith('--')) {
  console.error('usage: node suggest.mjs <changes.json> [--site <address>] [--dry-run]');
  process.exit(2);
}

const scripts = new URL('server/static/s/', import.meta.url);
const solver = readdirSync(scripts).find((name) => name.startsWith('pow.'));
const page = { postMessage: (counter) => (page.counter = counter) };
new Function('self', readFileSync(new URL(solver, scripts), 'utf8'))(page);

const hash = (data) => createHash('sha256').update(data).digest('hex');

const ask = async (path, body, type = 'application/json') => {
  const headers = { Origin: 'https://shlf.bid', 'User-Agent': 'shelf-suggest' };
  if (body) headers['Content-Type'] = type;
  const response = await fetch(site + path, { method: body ? 'POST' : 'GET', headers, body });
  const answer = await response.json().catch(() => ({}));
  if (response.ok) return answer;
  const errors = answer.errors ?? [{ message: `HTTP ${response.status}` }];
  throw Object.assign(new Error(errors[0].message), { errors });
};

const puzzle = async (text) => {
  const { token, bits } = await ask('/edits/challenge');
  page.onmessage({ data: { work: hash(token + text), bits } });
  return { token, counter: page.counter };
};

const uploaded = async (edit) => {
  const path = resolve(dirname(file), edit.value);
  if (!IMAGES.includes(edit.field) || !existsSync(path)) return edit;
  const bytes = readFileSync(path);
  const { token, counter } = await puzzle(hash(bytes));
  const query = `token=${token}&counter=${counter}`;
  const { image } = await ask(`/edits/image?${query}`, bytes, 'application/octet-stream');
  console.log(`uploaded ${edit.value}`);
  return { ...edit, value: image };
};

const send = async (edits, note) => {
  const batch = JSON.stringify({ edits, note });
  return ask('/edits', JSON.stringify({ ...(await puzzle(batch)), batch }));
};

/** Sends a batch without the changes the site refuses, and says why. */
const sendAccepted = async (edits, note) => {
  try {
    await send(edits, note);
    return edits.length;
  } catch (error) {
    const refused = new Map((error.errors ?? []).map(({ index, message }) => [index, message]));
    if (refused.size === 0 || refused.has(undefined)) throw error;
    for (const [index, message] of refused) {
      const { kind, id, field } = edits[index];
      console.log(`left out: ${kind} ${id} ${field}: ${message}`);
    }
    const rest = edits.filter((_, index) => !refused.has(index));
    return rest.length ? sendAccepted(rest, note) : 0;
  }
};

const { edits, note = '' } = JSON.parse(readFileSync(file, 'utf8'));
const log = `${file}.sent`;
const sent = new Set(existsSync(log) ? JSON.parse(readFileSync(log, 'utf8')) : []);
const waiting = edits.filter((edit) => !sent.has(hash(JSON.stringify(edit))));
console.log(`${waiting.length} of ${edits.length} changes to send`);

for (let at = 0; at < waiting.length && !isDryRun; at += PER_BATCH) {
  const batch = waiting.slice(at, at + PER_BATCH);
  const ready = [];
  for (const edit of batch) ready.push(await uploaded(edit));
  const count = await sendAccepted(ready, note);
  for (const edit of batch) sent.add(hash(JSON.stringify(edit)));
  writeFileSync(log, JSON.stringify([...sent]));
  console.log(`${count} changes wait for review`);
}
