import { ask, celebrate, element, own } from '/s/common.029f2ed33732.js';

const page = document.querySelector('main[data-page]');
const [, letter, id] = page?.dataset.page.match(/\/([abn])\/(\d+)/) ?? [];
const isHere = (entry) => entry.page.startsWith(`/${letter}/${id}`);

const isShown = (edit, values) => {
  const same = values.filter(({ field }) => field === edit.field);
  return edit.value
    ? same.some(({ value }) => value === edit.value)
    : !same.some(({ value }) => value === edit.old);
};

/** The page without what browsers and Cloudflare keep of it. */
const renew = async () => {
  const response = await fetch(location.pathname, { cache: 'reload' });
  const fresh = new DOMParser().parseFromString(await response.text(), 'text/html');
  page.replaceChildren(...fresh.querySelector('main').childNodes);
};

const show = async () => {
  const mine = own.all().filter(isHere);
  if (!letter || !mine.length) return;
  const kind = { a: 'author', b: 'work', n: 'new' }[letter];
  const language = page.dataset.page.split('/')[3] ?? '';
  const { values } = await ask(`/edits/page?kind=${kind}&id=${id}&language=${language}`);
  const edits = mine.flatMap((entry) => entry.edits);
  const waiting = edits.filter((edit) => !isShown(edit, values));
  const accepted = edits.length - waiting.length;

  const rows = waiting.map(({ label, value, old, preview }) =>
    element(
      'li',
      {},
      element('b', {}, label),
      ': ',
      preview ? element('img', { src: preview, width: 80, alt: label }) : value || `without ${old}`,
    ),
  );
  const box = element('aside', { className: 'mine' });
  if (accepted) {
    await renew();
    box.append(element('p', {}, `🎉 ${accepted} of your changes ${accepted === 1 ? 'is' : 'are'} live on this page. Thank you!`));
    own.save(own.all().flatMap((entry) => {
      if (!isHere(entry)) return [entry];
      const left = entry.edits.filter((edit) => waiting.some((other) => other.field === edit.field && other.value === edit.value));
      return left.length ? [{ ...entry, edits: left }] : [];
    }));
    celebrate();
  }
  if (rows.length) {
    box.append(element('p', {}, 'Your suggestions, only visible to you until they are checked:'), element('ul', {}, ...rows));
  }
  page.prepend(box);
};

show().catch(() => {});
