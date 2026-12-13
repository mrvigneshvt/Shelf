import { ask, celebrate, element, key, languageName, signedIn } from '/s/common.029f2ed33732.js';

const main = document.querySelector('#review');
const schema = await (await fetch('/edit.schema.json')).json();
const decide = (decision) => ask('/edits/queue', JSON.stringify(decision));
const button = (text, onclick, className = 'button', title = '') =>
  element('button', { type: 'button', className, onclick, title }, text);

const IMAGES = ['cover', 'photo'];
const LONG = 90;
const PORTION = 15;
const FILTERS = {
  All: () => true,
  Texts: ({ edit }) => ['summary', 'bio'].includes(edit.field),
  Images: ({ edit }) => IMAGES.includes(edit.field),
  Facts: ({ edit }) => !['summary', 'bio', ...IMAGES].includes(edit.field),
  'New books': ({ edit }) => edit.kind === 'new',
  'Look closer': ({ check }) => check === 'doubtful',
};

let changes = [];
let wanted = 'All';
let current;

const titleOf = ({ kind, field }) => {
  const rules = schema.$defs[kind]?.allOf ?? [];
  const rule = rules.find((known) => known.if.properties.field.const === field);
  return rule?.then.properties.value.title ?? field;
};

/** Words of both texts as kept, removed or added. */
const compared = (old, now) => {
  const before = old.split(/(\s+)/);
  const after = now.split(/(\s+)/);
  const lengths = Array.from({ length: before.length + 1 }, () => new Uint16Array(after.length + 1));
  for (let one = before.length - 1; one >= 0; one--) {
    for (let two = after.length - 1; two >= 0; two--) {
      lengths[one][two] =
        before[one] === after[two]
          ? lengths[one + 1][two + 1] + 1
          : Math.max(lengths[one + 1][two], lengths[one][two + 1]);
    }
  }
  const parts = [];
  const add = (tag, word) => {
    if (parts.at(-1)?.[0] === tag) parts.at(-1)[1] += word;
    else parts.push([tag, word]);
  };
  let [one, two] = [0, 0];
  while (one < before.length || two < after.length) {
    if (before[one] === after[two]) {
      add('span', before[one++]);
      two++;
    } else if (two >= after.length || (one < before.length && lengths[one + 1][two] >= lengths[one][two + 1])) {
      add('del', before[one++]);
    } else add('ins', after[two++]);
  }
  return parts.map(([tag, text]) => element(tag, {}, text));
};

/** Texts that share little are easier to read one after the other. */
const isRewritten = (old, now) => {
  const words = new Set(old.toLowerCase().split(/\s+/));
  const kept = now.toLowerCase().split(/\s+/).filter((word) => words.has(word));
  return kept.length < words.size / 3;
};

const waitingImage = async (name) => {
  const headers = { Authorization: `Bearer ${key}` };
  const response = await fetch(`/edits/image/${name}`, { headers });
  if (!response.ok) return element('p', { className: 'flaw' }, 'The image is gone.');
  const reader = new FileReader();
  const blob = await response.blob();
  await new Promise((done) => {
    reader.onload = done;
    reader.readAsDataURL(blob);
  });
  const image = element('img', { src: reader.result, alt: 'Suggested image' });
  image.onclick = () => image.classList.toggle('large');
  return image;
};

const imageChange = ({ edit, about }) => {
  const now = about?.image ? [element('img', { src: about.image, alt: 'Image now' }), ' → '] : [];
  const box = element('div', { className: 'images' }, ...now);
  if (edit.value === 'none') box.append('no image');
  else waitingImage(edit.value).then((image) => box.append(image));
  return box;
};

const shownValue = ({ field, value }) =>
  ['language', 'original_language', 'writing_language'].includes(field) ? languageName(value) : value;

const textChange = (edit) => {
  const { old = '', value } = edit;
  if (!value) return element('p', {}, element('del', {}, old), ' is removed');
  if (edit.field === 'deleted') return element('p', {}, element('del', {}, 'the whole book is deleted'));
  if (edit.field === 'merged_into') {
    const letter = edit.kind === 'author' ? 'a' : 'b';
    const link = element('a', { href: `/${letter}/${value}`, target: '_blank' }, `/${letter}/${value}`);
    return element('p', {}, 'leads to ', link, ' from now on');
  }
  if (!old) return element('p', { className: 'text' }, element('ins', {}, shownValue(edit)));
  if (value.length < LONG && old.length < LONG) {
    return element('p', {}, element('del', {}, old), ' → ', element('ins', {}, value));
  }
  if (!isRewritten(old, value)) return element('p', { className: 'text' }, ...compared(old, value));
  return element('div', { className: 'both' }, element('p', {}, element('del', {}, old)), element('p', {}, element('ins', {}, value)));
};

const sourceOf = ({ edit, check }) => {
  const line = element('span', { className: `source ${check}` });
  if (check === 'proven') line.append('✓ the source says so: ');
  if (check === 'doubtful') line.append('⚠ not found at the source: ');
  if (!/^https:\/\//.test(edit.source ?? '')) return line;
  const { hostname, pathname } = new URL(edit.source);
  const source = { href: edit.source, target: '_blank', rel: 'noopener noreferrer', title: edit.source };
  line.append(element('a', source, `${hostname.replace('www.', '')}${decodeURIComponent(pathname).slice(0, 40)}`));
  return line;
};

const place = ({ batch, index }) => ({ batch, index });

const toast = (text, undo) => {
  document.querySelector('.toast')?.remove();
  const box = element('div', { className: 'toast', role: 'status' }, text);
  if (undo) {
    box.append(button('Undo', async () => {
      await undo();
      box.remove();
      await load();
    }, 'quiet'));
  }
  document.body.append(box);
  setTimeout(() => box.remove(), 8000);
};

/** Many changes are more than one request may hold. New books stay in one piece. */
const takeAll = async (chosen) => {
  const portions = [[]];
  for (const group of Map.groupBy(chosen, keyOf).values()) {
    if (portions.at(-1).length + group.length > PORTION) portions.push([]);
    portions.at(-1).push(...group);
  }
  const all = { errors: [], batches: [], count: 0 };
  for (const portion of portions.filter(({ length }) => length)) {
    const taken = portion.map((change) => ({ ...place(change), edit: change.edit }));
    const { errors, batch, taken: count } = await decide({ take: taken });
    all.errors.push(...errors);
    all.batches.push(batch);
    all.count += count;
  }
  return all;
};

const settle = async (chosen, isTaken) => {
  if (!chosen.length) return;
  const next = following(chosen);
  for (const change of chosen) {
    change.flaw = '';
    change.row.classList.add('busy');
  }
  try {
    if (isTaken) {
      const { errors, batches, count } = await takeAll(chosen);
      for (const { batch: name, index, message } of errors) {
        const change = chosen.find((known) => known.batch === name && known.index === index);
        change.flaw = message;
      }
      if (count) toast(`${count} accepted. `, async () => {
        for (const undo of batches) await decide({ undo });
      });
    } else {
      await decide({ drop: chosen.map(place) });
      toast(`${chosen.length} rejected.`);
    }
  } catch (error) {
    for (const { row } of chosen) row.classList.remove('busy');
    toast(error.message);
    return;
  }
  changes = changes.filter((change) => !chosen.includes(change) || change.flaw);
  if (!changes.length) celebrate();
  show(next);
};

const visible = () => changes.filter(FILTERS[wanted]);
const following = (chosen) => {
  const shown = visible();
  const last = Math.max(...chosen.map((change) => shown.indexOf(change)));
  return shown[last + 1];
};

/** New books are taken or left as a whole, those that have a page not. */
const isWhole = ({ edit }) => edit.kind === 'new' && edit.id < 1000;
const together = (change) =>
  isWhole(change)
    ? changes.filter(({ batch, edit }) => batch === change.batch && edit.kind === 'new' && edit.id === change.edit.id)
    : [change];

const amend = (change) => {
  const { edit, row } = change;
  if (IMAGES.includes(edit.field) || !edit.value) return;
  const isLong = edit.value.length > LONG;
  const input = element(isLong ? 'textarea' : 'input', { value: edit.value, rows: 8 });
  input.ariaLabel = 'New value';
  const done = () => {
    change.edit = { ...edit, value: input.value.trim() };
    show(change);
  };
  input.onkeydown = (event) => {
    event.stopPropagation();
    if (event.key === 'Escape') show(change);
    if (event.key === 'Enter' && (!isLong || event.ctrlKey)) done();
  };
  row.querySelector('.change').replaceChildren(input, button('Done', done, 'quiet'));
  input.focus();
};

const rowOf = (change) => {
  const { edit } = change;
  const detail = edit.field === 'author' ? (edit.detail ? 'has a page' : 'new name') : edit.detail;
  const details = [edit.edition && `ISBN ${edit.edition}`, detail, edit.year, languageName(edit.language)];
  const row = element(
    'article',
    { className: 'review', tabIndex: -1 },
    element('div', { className: 'what' }, element('b', {}, titleOf(edit)), element('small', {}, details.filter(Boolean).join(' · '))),
    element('div', { className: 'change' }, IMAGES.includes(edit.field) ? imageChange(change) : textChange(edit), sourceOf(change), element('p', { className: 'flaw' }, change.flaw ?? '')),
  );
  if (!isWhole(change)) {
    row.append(
      element(
        'div',
        { className: 'decide' },
        button('✓', () => settle([change], true), 'yes', 'Accept (a)'),
        button('✕', () => settle([change], false), 'no', 'Reject (r)'),
        button('✎', () => amend(change), 'quiet', 'Change it first (e)'),
      ),
    );
  }
  row.onclick = (event) => {
    if (!event.target.closest('button, a, input, textarea')) select(change);
  };
  change.row = row;
  return row;
};

const cardOf = (group) => {
  const [{ about, note, editor, added, edit }] = group;
  const title = isWhole(group[0]) ? group.find((change) => change.edit.field === 'title')?.edit.value : about?.name;
  const by = isWhole(group[0]) ? group.find((change) => change.edit.field === 'author')?.edit.value : about?.by;
  const name = about?.link ? element('a', { href: about.link, target: '_blank' }, title) : (title ?? 'New book');
  const image = about?.image ? element('img', { src: about.image, alt: '', loading: 'lazy' }) : element('i');
  const kind = { new: isWhole(group[0]) ? 'New book' : 'Added by readers', author: 'Author', series: 'Series' }[edit.kind];
  const senders = new Set(changes.filter((change) => change.editor === editor));
  const head = element(
    'header',
    {},
    image,
    element(
      'div',
      {},
      element('h2', {}, name),
      element('small', {}, [kind, by, new Date(added * 1000).toLocaleDateString()].filter(Boolean).join(' · ')),
      note && element('small', { className: 'note' }, `“${note}”`),
    ),
  );
  const actions = element('div', { className: 'decide' });
  if (group.length > 1 || isWhole(group[0])) {
    actions.append(button(`✓ Accept all ${group.length}`, () => settle(group, true), 'yes', 'Accept this card (Shift A)'));
    actions.append(button('✕', () => settle(group, false), 'no', 'Reject this card'));
  }
  if (senders.size > group.length) {
    const drop = () => {
      if (confirm(`Reject all ${senders.size} changes of this sender?`)) settle([...senders], false);
    };
    actions.append(button('Reject sender', drop, 'quiet', `${senders.size} changes wait from here`));
  }
  head.append(actions);
  return element('section', { className: 'card' }, head, ...group.map(rowOf));
};

const keyOf = ({ batch, edit }) => {
  if (edit.kind === 'new') return `new ${edit.id < 1000 ? batch : ''} ${edit.id}`;
  return `${edit.kind === 'edition' ? 'work' : edit.kind} ${edit.id}`;
};

const select = (change) => {
  current?.row?.classList.remove('current');
  current = change;
  if (!change?.row) return;
  change.row.classList.add('current');
  change.row.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
};

const show = (next) => {
  const shown = visible();
  const groups = [...Map.groupBy(shown, keyOf).values()];
  const filters = Object.keys(FILTERS).map((name) => {
    const count = changes.filter(FILTERS[name]).length;
    const choose = () => {
      wanted = name;
      show();
    };
    const chip = button(`${name} ${count}`, choose, 'chip');
    chip.ariaPressed = name === wanted;
    return count || name === wanted ? chip : undefined;
  });
  const safe = shown.filter(({ check }) => check !== 'doubtful');
  const all = button(`Accept all ${safe.length}`, () => {
    if (confirm(`Accept ${safe.length} changes? You can undo it afterwards.`)) settle(safe, true);
  }, 'button go');
  main.replaceChildren(
    signedIn(),
    element('h1', {}, changes.length ? `${changes.length} changes to check` : 'All done 🎉'),
    ...(changes.length
      ? [
          element('div', { className: 'bar' }, ...filters.filter(Boolean), ...(safe.length > 1 ? [all] : [])),
          element('p', { className: 'muted keys' }, 'Keys: j and k move, a accepts, r rejects, e changes, Shift A accepts the whole card.'),
        ]
      : []),
    ...groups.map(cardOf),
    recentBox,
  );
  select(shown.includes(next) ? next : shown[0]);
};

const recentBox = element('details', { className: 'recent' });
const recentRow = ({ batch, index, kind, id, field, value, old, about }) => {
  const undo = button('Undo', async () => {
    await decide({ revert: [{ batch, index }] });
    await load();
  }, 'quiet');
  const link = about ? element('a', { href: about.link }, about.name) : `${kind} ${id}`;
  return element('li', {}, link, ` · ${field.replaceAll('_', ' ')}: ${(value || `removed ${old}`).slice(0, 90)} `, undo);
};

const load = async () => {
  const { waiting, recent } = await ask('/edits/queue');
  changes = waiting.flatMap(({ batch, editor, note, added, edits, about, checks, places }) =>
    edits.map((edit, at) => ({ batch, editor, note, added, edit, about: about[at], check: checks[at], index: places[at] })),
  );
  recentBox.replaceChildren(element('summary', {}, 'Recently accepted'), element('ul', {}, ...recent.map(recentRow)));
  show();
};

addEventListener('keydown', (event) => {
  if (!current || event.ctrlKey || event.metaKey || event.altKey) return;
  if (event.target.closest('input, textarea, select')) return;
  const shown = visible();
  const at = shown.indexOf(current);
  const card = shown.filter((change) => keyOf(change) === keyOf(current));
  const actions = {
    j: () => select(shown[at + 1] ?? current),
    k: () => select(shown[at - 1] ?? current),
    a: () => settle(together(current), true),
    A: () => settle(card, true),
    r: () => settle(together(current), false),
    e: () => amend(current),
  };
  if (!actions[event.key]) return;
  event.preventDefault();
  actions[event.key]();
});

if (key) {
  load().catch((error) => main.append(signedIn(), element('p', { className: 'flaw' }, error.message)));
} else {
  main.append(element('h1', {}, 'Review'), element('p', {}, 'Open this page once with your key: /review#key=…'));
}
