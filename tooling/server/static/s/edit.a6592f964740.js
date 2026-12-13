import {
  ask,
  celebrate,
  element,
  key,
  languageName,
  own,
  parameters,
  sendBatch,
  sendImage,
} from '/s/common.575e08b03d6f.js';

const FIRST = {
  work: ['title', 'summary', 'cover', 'first_published', 'series'],
  author: ['name', 'bio', 'photo', 'born', 'died'],
  new: ['title', 'author', 'language', 'summary', 'cover', 'first_published', 'isbn'],
};
const NEEDED = ['title', 'author', 'language'];
const WRITTEN = ['title', 'summary', 'cover', 'name', 'bio'];
const BATCH = 50;

const main = document.querySelector('#edit');
const schema = await (await fetch('/edit.schema.json')).json();
const { languages } = await (await fetch('/api/v1/languages')).json();

const rulesOf = (kind) => {
  const rules = schema.$defs[kind].allOf.map(({ if: { properties }, then }) => [
    properties.field.const,
    { required: [], ...then.properties, ...then },
  ]);
  return new Map(rules);
};

const labelled = (label, ...inputs) => element('label', {}, label, ...inputs);
const button = (text, onclick, className = 'button') =>
  element('button', { type: 'button', className, onclick }, text);

const picture = (value, now) => {
  const input = element('input', { type: 'hidden', name: 'value', value });
  const shown = element('img', { alt: '', hidden: !now, width: 120 });
  if (now) shown.src = now;
  shown.onerror = () => {
    shown.hidden = true;
  };
  const state = element('small', {}, 'JPEG, PNG or WebP. Drop it here or choose a file.');
  const take = async (file) => {
    if (!file) return;
    state.textContent = 'Uploading…';
    try {
      const { name, preview } = await sendImage(file);
      Object.assign(input, { value: name });
      input.dataset.preview = preview;
      Object.assign(shown, { src: preview, hidden: false });
      state.textContent = 'Ready.';
    } catch (error) {
      state.textContent = error.errors ? error.message : 'This image cannot be read.';
    }
  };
  const chooser = element('input', { type: 'file', accept: 'image/*' });
  chooser.onchange = () => take(chooser.files[0]);
  const place = element('span', { className: 'picture' }, shown, chooser, state, input);
  place.ondragover = (event) => event.preventDefault();
  place.ondrop = (event) => {
    event.preventDefault();
    take(event.dataTransfer.files[0]);
  };
  return place;
};

const inputFor = (name, rule, value, image) => {
  const example = rule.examples?.[0] ?? '';
  if (rule.format === 'image') return picture(value, image);
  if (rule.format === 'text') {
    const rows = Math.min(14, Math.max(4, Math.ceil(value.length / 90)));
    return element('textarea', { name, value, rows, placeholder: example });
  }
  const options =
    rule.format === 'language' ? languages.map(({ code }) => code) : rule.enum;
  if (!options) {
    const input = element('input', { name, value, placeholder: example, autocomplete: 'off' });
    if (rule.pattern) input.pattern = rule.pattern;
    return input;
  }
  const known = value && !options.includes(value) ? [value] : [];
  const label = rule.format === 'language' ? languageName : (option) => option;
  const choices = ['', ...known, ...options].map((option) =>
    element('option', { value: option }, label(option)),
  );
  return Object.assign(element('select', { name }, ...choices), { value });
};

const valueIn = (row, name) => row.querySelector(`[name=${name}]`)?.value.trim() ?? '';

/** One value of a field, with what it was before. */
const valueRow = (field, rule, edit = {}, image = undefined) => {
  const row = element('div', { className: 'value' });
  const before = { value: '', detail: '', year: '', ...edit };
  const parts = [inputFor('value', rule.value, before.value, image)];
  if (rule.detail) parts.push(labelled(rule.detail.title, inputFor('detail', rule.detail, before.detail)));
  if (rule.required.includes('year')) {
    const year = { type: 'number', min: 1, max: 2100, name: 'year', value: before.year ?? '' };
    parts.push(labelled('Year', element('input', year)));
  }
  const isFixed = before.value ? ['title', 'name'].includes(field) : rule['x-single'];
  const remove = button('Remove', () => {
    const isGone = row.classList.toggle('gone');
    remove.textContent = isGone ? 'Keep' : 'Remove';
    if (isGone && !before.value) row.remove();
  }, 'quiet');
  row.append(...parts, ...(isFixed ? [] : [remove]), element('p', { className: 'flaw' }));
  return Object.assign(row, { field, before });
};

const changeOf = (row, target) => {
  const value = row.classList.contains('gone') ? '' : valueIn(row, 'value');
  const detail = value && valueIn(row, 'detail');
  const year = value && valueIn(row, 'year');
  const { before } = row;
  const isSame =
    value === before.value && detail === before.detail && `${year}` === `${before.year ?? ''}`;
  if (isSame || (!value && !before.value)) return undefined;
  const edit = { kind: target.kind, id: target.id, field: row.field, value };
  if (before.value) edit.old = before.value;
  if (detail) edit.detail = detail;
  if (year) edit.year = Number(year);
  if (target.kind !== 'new' && WRITTEN.includes(row.field)) edit.language = target.language;
  return edit;
};

const sourceInput = () =>
  element('input', { name: 'source', type: 'url', placeholder: 'https://…', autocomplete: 'off' });

const ending = (send) => {
  const source = sourceInput();
  const note = element('input', { name: 'note', maxLength: 500, autocomplete: 'off' });
  const status = element('p', { className: 'status', role: 'status' });
  const go = element('button', { className: 'button go' }, key ? 'Save' : 'Suggest changes');
  const form = element(
    'form',
    { className: 'editor', noValidate: true },
    labelled('Where can this be read? One page for all changes, not needed for your own words.', source),
    ...(key ? [] : [labelled('Anything the reviewer should know? (optional)', note)]),
    element('p', { className: 'actions' }, go),
    status,
  );
  form.onsubmit = async (event) => {
    event.preventDefault();
    go.disabled = true;
    status.textContent = 'Sending…';
    try {
      await send(source.value.trim(), note.value.trim(), status);
    } catch (error) {
      status.textContent = error.message;
    }
    go.disabled = false;
  };
  return form;
};

const thank = (count, links, again) => {
  const total = own.count();
  const changes = (number) => `${number} ${number === 1 ? 'change' : 'changes'}`;
  const next = key
    ? 'It is on the pages now.'
    : 'Someone checks it soon. Until then only you see it on the page.';
  main.replaceChildren(
    element('h1', {}, total > count ? 'Wonderful, thank you!' : 'Your first contribution, thank you!'),
    element('p', { className: 'sub' }, `You sent ${changes(count)}. ${next}`),
    element('p', {}, `You have improved the library ${total} ${total === 1 ? 'time' : 'times'} from this browser.`),
    element(
      'p',
      { className: 'actions' },
      ...links.slice(0, 3).map((href) => element('a', { className: 'button go', href }, 'See the page')),
      button('Edit something else', again),
    ),
  );
  scrollTo(0, 0);
  celebrate();
  if (key) setTimeout(() => links.slice(0, 3).map((link) => fetch(link, { cache: 'reload' })), 7000);
};

const remember = (page, name, edits, rows = []) => {
  const titled = edits.map((edit, index) => {
    const { label, preview } = rows[index] ?? {};
    return { ...edit, label: label ?? edit.field, preview };
  });
  own.add({ page, name, edits: titled });
};

const search = (label, choose, kinds = ['work', 'author']) => {
  const input = element('input', { type: 'search', autocomplete: 'off', placeholder: label });
  input.ariaLabel = label;
  const list = element('div', { className: 'found' });
  let timer;
  input.oninput = () => {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      const query = input.value.trim();
      if (query.length < 2) return list.replaceChildren();
      const { suggestions } = await ask(`/suggest?q=${encodeURIComponent(query)}&limit=8`);
      if (query !== input.value.trim()) return;
      const wanted = suggestions.filter(({ kind }) => kinds.includes(kind));
      const found = wanted.map((suggestion) => {
        const { kind, author, year, label: text } = suggestion;
        const detail = kind === 'author' ? 'Author' : [author, year].filter(Boolean).join(' · ');
        const choice = button(text, () => choose(suggestion), 'choice');
        choice.append(element('small', {}, detail));
        return choice;
      });
      list.replaceChildren(...found);
    }, 150);
  };
  return element('div', { className: 'search' }, input, list);
};

const open = (hash) => {
  location.hash = hash;
};

const start = () => {
  const choose = ({ kind, id, language }) =>
    open(`page=${kind === 'author' ? `/a/${id}` : `/b/${id}/${language}`}`);
  const sent = own.all().reverse().slice(0, 10);
  main.replaceChildren(
    element('h1', {}, 'Improve the library'),
    element('p', { className: 'sub' }, 'Fix a mistake, write a description, add a cover. No account needed.'),
    search('Which book or author?', choose),
    element(
      'p',
      { className: 'actions' },
      button('Add a missing book', () => open('new=')),
      button('Change many at once', () => open('many=')),
      ...(key ? [element('a', { className: 'button', href: '/review' }, 'Review suggestions')] : []),
    ),
  );
  if (!sent.length) return;
  const rows = sent.map(({ page, name, edits }) =>
    element('li', {}, element('a', { href: page }, name), ` · ${edits.map((edit) => edit.label).join(', ')}`),
  );
  main.append(element('h2', {}, 'Sent from this browser'), element('ul', {}, ...rows));
};

/** The fields of a book or author, filled ones first, the others one click away. */
const fieldset = (kind, values, image) => {
  const rules = rulesOf(kind);
  const shown = element('div');
  const more = element('p', { className: 'more' });
  const show = (field, edits) => {
    const rule = rules.get(field);
    const { title } = rule.value;
    const rows = element('div', {}, ...edits.map((edit) => valueRow(field, rule, edit, image)));
    const needed = kind === 'new' && NEEDED.includes(field) ? ' *' : '';
    const add = button(`Add another ${title.toLowerCase()}`, () => rows.append(valueRow(field, rule)), 'quiet');
    const heading = element('h3', {}, title + needed);
    shown.append(
      element('section', { className: 'field' }, heading, rows, ...(rule['x-single'] ? [] : [add])),
    );
  };
  const filled = new Map([...rules.keys()].map((field) => [field, []]));
  for (const edit of values) filled.get(edit.field)?.push(edit);
  const isShown = (field) => FIRST[kind].includes(field) || filled.get(field).length > 0;
  for (const field of [...FIRST[kind], ...rules.keys()]) {
    if (!isShown(field) || !filled.has(field)) continue;
    const edits = filled.get(field);
    show(field, edits.length ? edits : [undefined]);
    filled.delete(field);
  }
  for (const field of filled.keys()) {
    const chip = button(`+ ${rules.get(field).value.title}`, () => {
      show(field, [undefined]);
      chip.remove();
      shown.lastElementChild.querySelector('input, textarea, select')?.focus();
    }, 'chip');
    more.append(chip);
  }
  return element('div', {}, shown, element('h3', {}, 'Add more'), more);
};

const collected = (container, target, source) => {
  const rows = [...container.querySelectorAll('.value')];
  const found = rows.map((row) => [row, changeOf(row, target)]).filter(([, edit]) => edit);
  for (const row of rows) row.querySelector('.flaw').textContent = '';
  if (source) for (const [, edit] of found) edit.source = source;
  return found;
};

const submit = async (found, page, name, note, status) => {
  if (!found.length) throw new Error('Nothing is changed yet.');
  const edits = found.map(([, edit]) => edit);
  try {
    const { links } = await sendBatch(edits, note);
    const rows = found.map(([row]) => ({
      label: row.closest('.field')?.querySelector('h3').textContent.replace(' *', ''),
      preview: row.querySelector('[name=value]')?.dataset.preview,
    }));
    remember(page || links?.[0] || '/edit', name, edits, rows);
    thank(edits.length, page ? [page] : (links ?? []), () => open(''));
  } catch (error) {
    if (!error.errors) throw error;
    const unplaced = error.errors.filter(({ index }) => index === undefined);
    for (const { index, message } of error.errors) {
      if (index !== undefined) found[index][0].querySelector('.flaw').textContent = message;
    }
    main.querySelector('.flaw:not(:empty)')?.scrollIntoView({ block: 'center' });
    status.textContent = unplaced[0]?.message ?? 'Please look at the marked fields.';
  }
};

const editPage = async (page) => {
  const [, letter, id, language = ''] = page.match(/\/([abn])\/(\d+)(?:\/(\w+))?/) ?? [];
  const kind = { a: 'author', b: 'work', n: 'new' }[letter];
  if (!kind) return start();
  const target = await ask(`/edits/page?kind=${kind}&id=${id}&language=${language}`);
  const fields = fieldset(kind, target.values, target.image);
  const choice = element('select', {}, ...target.languages.map((code) =>
    element('option', { value: code, selected: code === target.language }, languageName(code)),
  ));
  choice.onchange = () => open(`page=${target.link.replace(/\w+$/, choice.value)}`);
  main.replaceChildren(
    element('h1', {}, target.name),
    element('p', { className: 'sub' }, 'Change what is wrong, add what is missing. ', element('a', { href: target.link }, 'Back to the page')),
    ...(target.languages.length > 1 ? [labelled('Language of title, texts and cover', choice)] : []),
    fields,
    ending((source, note, status) =>
      submit(collected(fields, target, source), target.link, target.name, note, status),
    ),
  );
};

const addBook = (title) => {
  const values = title ? [{ field: 'title', value: title }] : [];
  const fields = fieldset('new', values);
  for (const row of fields.querySelectorAll('.value')) row.before.value = '';
  const known = element('p', { className: 'flaw' });
  const input = fields.querySelector('.value [name=value]');
  input.onchange = async () => {
    const { suggestions } = await ask(`/suggest?q=${encodeURIComponent(input.value)}&limit=5`);
    const title = input.value.trim().toLowerCase();
    const isAlike = (label) => label.toLowerCase().includes(title) || title.includes(label.toLowerCase());
    const alike = suggestions.filter(({ kind, label }) => kind === 'work' && isAlike(label));
    const books = title ? alike.slice(0, 3) : [];
    const links = books.map(({ id, language, label, author }) =>
      element('a', { href: `/b/${id}/${language}`, target: '_blank' }, `${label} (${author})`),
    );
    known.replaceChildren(...(links.length ? ['Is it one of these? ', ...links.flatMap((link) => [link, ' '])] : []));
  };
  input.closest('.value').append(known);
  if (title) input.onchange();
  main.replaceChildren(
    element('h1', {}, 'Add a missing book'),
    element('p', { className: 'sub' }, 'Title, author and language are enough. A cover and a few sentences make it lovely.'),
    fields,
    ending((source, note, status) => {
      const found = collected(fields, { kind: 'new', id: 1 }, source);
      const name = found.find(([row]) => row.field === 'title')?.[1].value;
      return submit(found, '', name ?? 'New book', note, status);
    }),
  );
};

const editSeries = async (page) => {
  const [, id, language] = page.match(/\/series\/(\d+)(?:\/(\w+))?/) ?? [];
  const series = await ask(`/edits/page?kind=series&id=${id}&language=${language ?? ''}`);
  const name = element('input', { value: series.name });
  const list = element('div', { className: 'volumes' });
  const volume = ({ id: work, title, position }, isNew) => {
    const number = element('input', { type: 'number', min: 1, max: 999, value: position || '', ariaLabel: 'Number' });
    const row = element('div', { className: 'value' }, number, element('span', {}, title));
    row.append(button('Remove', () => (isNew ? row.remove() : row.classList.toggle('gone')), 'quiet'));
    row.append(element('p', { className: 'flaw' }));
    list.append(Object.assign(row, { work, title, number, position: position || '', isNew }));
  };
  for (const entry of series.works) volume(entry);
  const add = search('Add a book to this series', ({ id: work, label }) => volume({ id: work, title: label }, true), ['work']);
  main.replaceChildren(
    element('h1', {}, `Series: ${series.name}`),
    element('p', { className: 'sub' }, 'Number the books in reading order, add missing ones, remove wrong ones.'),
    element('div', { className: 'editor' }, labelled('Name of the series', name)),
    list,
    add,
    ending(async (source, note, status) => {
      const found = [...list.children].flatMap((row) => {
        const isGone = row.classList.contains('gone');
        const detail = isGone ? '' : row.number.value;
        const value = isGone ? '' : name.value.trim();
        const isSame = !row.isNew && value === series.name && detail === `${row.position}`;
        if (isSame) return [];
        const edit = { kind: 'work', id: row.work, field: 'series', value };
        if (!row.isNew) edit.old = series.name;
        if (detail) edit.detail = detail;
        if (source) edit.source = source;
        return [[row, edit]];
      });
      if (found.length > BATCH) return sendMany(found.map(([, edit]) => edit), note, status);
      return submit(found, page, series.name, note, status);
    }),
  );
};

const sendMany = async (edits, note, status) => {
  const links = new Set();
  for (let at = 0; at < edits.length; at += BATCH) {
    status.textContent = `Sending ${at + 1} to ${Math.min(at + BATCH, edits.length)} of ${edits.length}…`;
    try {
      const answer = await sendBatch(edits.slice(at, at + BATCH), note);
      for (const link of answer.links ?? []) links.add(link);
    } catch (error) {
      const lines = (error.errors ?? []).map(({ index, message }) =>
        index === undefined ? message : `Row ${at + index + 1}: ${message}`,
      );
      const sent = at ? ` The first ${at} were sent, remove them before you try again.` : '';
      throw new Error((lines.slice(0, 10).join('\n') || error.message) + sent);
    }
  }
  remember([...links][0] ?? '/edit', `${edits.length} changes at once`, edits);
  thank(edits.length, [...links], () => open(''));
};

/** Rows of a table with commas, semicolons or tabs, quoted or not. */
const table = (text) => {
  const first = text.slice(0, text.indexOf('\n') >>> 0);
  const separator = ['\t', ';', ','].find((mark) => first.includes(mark)) ?? ',';
  const rows = [[]];
  let cell = '';
  let isQuoted = false;
  for (let at = 0; at < text.length; at++) {
    const letter = text[at];
    if (letter === '"' && isQuoted && text[at + 1] === '"') cell += text[++at];
    else if (letter === '"') isQuoted = !isQuoted;
    else if (letter === separator && !isQuoted) {
      rows.at(-1).push(cell);
      cell = '';
    } else if (letter === '\n' && !isQuoted) {
      rows.at(-1).push(cell);
      cell = '';
      rows.push([]);
    } else if (letter !== '\r' || isQuoted) cell += letter;
  }
  rows.at(-1).push(cell);
  return rows.filter((row) => row.some((value) => value.trim()));
};

const parsed = (text) => {
  if (/^\s*[[{]/.test(text)) {
    const batch = JSON.parse(text);
    return Array.isArray(batch) ? batch : batch.edits;
  }
  const [head, ...rows] = table(text);
  const names = head.map((name) => name.trim().toLowerCase());
  return rows.map((row) => {
    const cells = names.map((name, at) => [name, (row[at] ?? '').trim()]);
    const { page, ...edit } = Object.fromEntries(cells.filter(([name, value]) => value || name === 'value'));
    const [, letter, id, language] = (page ?? '').match(/\/([abn])\/(\d+)(?:\/(\w+))?/) ?? [];
    if (letter) {
      edit.kind = { a: 'author', b: 'work', n: 'new' }[letter];
      edit.id = id;
      if (language && WRITTEN.includes(edit.field)) edit.language ??= language;
    }
    edit.id = Number(edit.id);
    if (edit.year) edit.year = Number(edit.year);
    return edit;
  });
};

const editMany = () => {
  const example = 'page;field;value;detail\nhttps://shlf.bid/b/151919/en;main_character;Ellen Tebbits;\nhttps://shlf.bid/b/151919/en;title_translation;Il segreto di Ellen;it';
  const text = element('textarea', { rows: 14, placeholder: example, spellcheck: false });
  text.ariaLabel = 'Table or JSON';
  const file = element('input', { type: 'file', accept: '.csv,.tsv,.txt,.json' });
  const count = element('p', { className: 'muted' });
  const update = () => {
    try {
      const { length } = text.value.trim() ? parsed(text.value) : [];
      count.textContent = length ? `${length} changes, sent ${BATCH} at a time.` : '';
    } catch {
      count.textContent = 'This is neither a table nor JSON yet.';
    }
  };
  text.oninput = update;
  file.onchange = async () => {
    text.value = await file.files[0].text();
    update();
  };
  const fields = Object.keys(FIRST).map((kind) => {
    const names = [...rulesOf(kind)].map(([field]) => field).join(', ');
    return element('p', {}, element('b', {}, kind), `: ${names}`);
  });
  main.replaceChildren(
    element('h1', {}, 'Change many at once'),
    element('p', { className: 'sub' }, 'Paste rows from a spreadsheet or choose a CSV or JSON file.'),
    element('div', { className: 'editor' }, text, file, count),
    element(
      'details',
      {},
      element('summary', {}, 'Columns and fields'),
      element('p', {}, 'The first row names the columns: page (address on shlf.bid), field, value, and if needed old (the value to replace), detail, year, language, source. An empty value removes the old one.'),
      ...fields,
      element('p', {}, 'JSON follows this ', element('a', { href: '/edit.schema.json' }, 'schema'), '.'),
    ),
    ending((source, note, status) => {
      const edits = parsed(text.value);
      if (!edits?.length) throw new Error('There are no changes yet.');
      if (source) for (const edit of edits) edit.source ??= source;
      return sendMany(edits, note, status);
    }),
  );
};

const show = async () => {
  const wanted = new URLSearchParams(location.hash.slice(1));
  const page = wanted.get('page') ?? '';
  try {
    if (wanted.has('new')) addBook(wanted.get('new'));
    else if (wanted.has('many')) editMany();
    else if (page.includes('/series/')) await editSeries(page);
    else if (page) await editPage(page);
    else start();
  } catch (error) {
    main.replaceChildren(element('h1', {}, 'Improve the library'), element('p', {}, error.message), button('Start again', () => open('')));
  }
};

addEventListener('hashchange', show);
parameters.delete('key');
show();
