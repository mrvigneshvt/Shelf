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
  signedIn,
} from '/s/common.029f2ed33732.js';

const FIRST = {
  work: ['title', 'author', 'summary', 'cover', 'first_published', 'series'],
  author: ['name', 'bio', 'photo', 'born', 'died'],
  new: ['title', 'author', 'language', 'summary', 'cover', 'first_published', 'isbn'],
};
const NEEDED = ['title', 'author', 'language'];
const WRITTEN = ['title', 'summary', 'cover', 'name', 'bio', 'series'];
const NO_IMAGE = 'none';
const HIDDEN = ['merged_into', 'deleted'];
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
  const none = button('This image is wrong, show none', () => {
    const isNone = input.value === NO_IMAGE;
    input.value = isNone ? value : NO_IMAGE;
    shown.hidden = !isNone;
    none.textContent = isNone ? 'This image is wrong, show none' : 'Keep the image';
  }, 'quiet');
  const extras = now ? [none] : [];
  const place = element('span', { className: 'picture' }, shown, chooser, state, ...extras, input);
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

/** The name of an author, best one with a page, whose number the detail keeps. */
const authorInputs = (before) => {
  const name = element('input', { name: 'value', value: before.value, autocomplete: 'off', placeholder: 'Type a name and choose' });
  const number = element('input', { type: 'hidden', name: 'detail', value: before.detail });
  const list = element('div', { className: 'found' });
  let timer;
  name.oninput = () => {
    number.value = '';
    clearTimeout(timer);
    timer = setTimeout(async () => {
      const query = name.value.trim();
      if (query.length < 2) return list.replaceChildren();
      const { results } = await ask(`/api/v1/authors?q=${encodeURIComponent(query)}&limit=6`);
      const choices = results.map(({ id, name: known, work_count: count }) => {
        const choice = button(known, () => {
          name.value = known;
          number.value = id;
          list.replaceChildren();
        }, 'choice');
        choice.append(element('small', {}, `${count} books`));
        return choice;
      });
      list.replaceChildren(...choices);
    }, 200);
  };
  return [element('div', { className: 'author' }, name, list), number];
};

/** What the inputs of a row say. Facts can have details the form does not show. */
const stateOf = (row) => ['value', 'detail', 'year'].map((name) => valueIn(row, name)).join('\n');

/** One value of a field, with what it was before. */
const valueRow = (field, rule, edit = {}, image = undefined) => {
  const row = element('div', { className: 'value' });
  const before = { value: '', detail: '', year: '', ...edit };
  const isAuthor = rule.detail?.title === 'Number of the author';
  const parts = isAuthor ? authorInputs(before) : [inputFor('value', rule.value, before.value, image)];
  if (rule.detail && !isAuthor) parts.push(labelled(rule.detail.title, inputFor('detail', rule.detail, before.detail)));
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
  return Object.assign(row, { field, before, start: stateOf(row) });
};

const changeOf = (row, target) => {
  const isGone = row.classList.contains('gone');
  const value = isGone ? '' : valueIn(row, 'value');
  const detail = value && valueIn(row, 'detail');
  const year = value && valueIn(row, 'year');
  const { before } = row;
  if ((!isGone && stateOf(row) === row.start) || (!value && !before.value)) return undefined;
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
    ...(key ? [signedIn()] : []),
    element('h1', {}, 'Improve the library'),
    element('p', { className: 'sub' }, 'Fix a mistake, write a description, add a cover. No account needed.'),
    search('Which book or author?', choose),
    element(
      'p',
      { className: 'actions' },
      button('Add a missing book', () => open('new=')),
      button('Change many at once', () => open('many=')),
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
  const listed = [...rules.keys()].filter((field) => !HIDDEN.includes(field));
  const filled = new Map(listed.map((field) => [field, []]));
  for (const edit of values) filled.get(edit.field)?.push(edit);
  const isShown = (field) => FIRST[kind].includes(field) || filled.get(field)?.length > 0;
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

const EDITION = ['year', 'publisher', 'format', 'pages', 'language', 'translator', 'narrator'];

/** The editions of a book with an ISBN, each one opens on a click. */
const editionList = (editions) => {
  const rules = rulesOf('edition');
  const list = element('div');
  const show = ({ isbn, values }, isNew) => {
    const overview = [values.year, values.publisher, values.format].filter(Boolean).join(' · ');
    const fields = EDITION.map((field) => {
      const rule = rules.get(field);
      const value = values[field] ?? '';
      const cell = labelled(rule.value.title, inputFor('value', rule.value, value));
      return Object.assign(cell, { field, before: value });
    });
    const remove = button('This edition does not belong here', () => {
      if (isNew) return card.remove();
      const isGone = card.classList.toggle('gone');
      remove.textContent = isGone ? 'Keep this edition' : 'This edition does not belong here';
    }, 'quiet');
    const card = element(
      'details',
      { className: 'printing', open: isNew },
      element('summary', {}, element('b', {}, isbn), overview && ` · ${overview}`),
      element('div', { className: 'cells' }, ...fields),
      remove,
      element('p', { className: 'flaw' }),
    );
    list.append(Object.assign(card, { isbn, fields, isNew }));
  };
  for (const edition of editions) show(edition, false);
  const isbn = element('input', { placeholder: '9783161484100', inputMode: 'numeric', autocomplete: 'off' });
  isbn.ariaLabel = 'ISBN of the new edition';
  const problem = element('p', { className: 'flaw' });
  const add = button('Add an edition', () => {
    const digits = isbn.value.replace(/\D/g, '');
    const isKnown = [...list.children].some((card) => card.isbn === digits);
    problem.textContent = digits.length === 13 ? (isKnown ? 'This edition is listed above.' : '') : 'An ISBN has 13 digits.';
    if (problem.textContent) return;
    show({ isbn: digits, values: {} }, true);
    isbn.value = '';
  });
  const section = element(
    'section',
    { className: 'field' },
    element('h3', {}, `Editions (${editions.length})`),
    list,
    element('div', { className: 'value' }, isbn, add, problem),
  );
  return Object.assign(section, { cards: () => [...list.children] });
};

const editionChanges = (section, id, source) =>
  section.cards().flatMap((card) => {
    const { isbn, isNew } = card;
    const base = { kind: 'edition', id, edition: isbn, ...(source && { source }) };
    card.querySelector('.flaw').textContent = '';
    if (card.classList.contains('gone')) {
      return [[card, { ...base, field: 'isbn', value: '', old: isbn }]];
    }
    const changed = card.fields.flatMap((cell) => {
      const { field, before } = cell;
      const value = valueIn(cell, 'value');
      return value === before ? [] : [{ ...base, field, value, ...(before && { old: before }) }];
    });
    if (isNew && !changed.length) throw new Error(`Please fill in something about ${isbn}.`);
    return changed.map((edit) => [card, edit]);
  });

/** For reviewers: what was changed on this page, each with a way back. */
const historyBox = async ({ kind, id }) => {
  const { changes } = await ask(`/edits/history?kind=${kind}&id=${id}`);
  if (!changes.length) return undefined;
  const list = element('ul', { className: 'history' });
  const box = element('details', { className: 'field' }, element('summary', {}, `Changes made here (${changes.length})`), list);
  const undo = async (chosen) => {
    await ask('/edits/queue', JSON.stringify({ revert: chosen.map(({ batch, index }) => ({ batch, index })) }));
    setTimeout(show, 1500);
  };
  for (const change of changes) {
    const { field, value, old, edition, added, language } = change;
    const what = [field.replaceAll('_', ' '), edition, languageName(language)].filter(Boolean).join(' · ');
    const row = element('li', {}, element('b', {}, what), `: ${(value || `removed ${old}`).slice(0, 120)} `);
    const again = button('Undo', async () => {
      again.disabled = true;
      again.textContent = 'Undoing…';
      await undo([change]);
    }, 'quiet');
    row.append(element('small', {}, new Date(added * 1000).toLocaleDateString()), ' ', again);
    list.append(row);
  }
  if (changes.length > 1) {
    box.append(button(`Undo all ${changes.length}`, async () => {
      if (confirm('Undo everything that was changed on this page?')) await undo(changes);
    }, 'quiet'));
  }
  return box;
};

/** Takes a book that readers added away, or asks for that. */
const deleteBox = (target) => {
  const status = element('p', { className: 'flaw' });
  const go = button(key ? 'Delete this book' : 'Suggest deleting this book', async () => {
    if (!confirm(key ? `Delete “${target.name}”?` : `Should “${target.name}” be deleted?`)) return;
    go.disabled = true;
    status.textContent = 'Sending…';
    try {
      await sendBatch([{ kind: 'new', id: target.id, field: 'deleted', value: 'yes' }]);
      main.replaceChildren(
        element('h1', {}, key ? 'Deleted' : 'Thank you'),
        element('p', {}, key ? `“${target.name}” is gone. ` : 'Someone checks this soon.'),
        element('p', { className: 'actions' }, button('Edit something else', () => open(''))),
      );
    } catch (error) {
      status.textContent = error.message;
      go.disabled = false;
    }
  });
  return element('section', { className: 'field' }, element('h3', {}, 'Does this book not belong here?'), go, status);
};

/** Says that this book or author is another one that stays. */
const mergeBox = (target) => {
  const kind = target.kind;
  const chosen = element('p');
  const box = element('details', { className: 'field' }, element('summary', {}, `Is this a duplicate of another ${kind === 'work' ? 'book' : 'author'}?`));
  const pick = search('Which one should stay?', ({ id, label, author }) => {
    box.into = id === target.id ? undefined : `${id}`;
    const text = box.into ? `This page will lead to: ${[label, author].filter(Boolean).join(', ')} ` : 'Please choose another one.';
    chosen.replaceChildren(text, ...(box.into ? [button('Undo', () => {
      box.into = undefined;
      chosen.replaceChildren();
    }, 'quiet')] : []));
  }, [kind]);
  box.append(pick, chosen, element('p', { className: 'flaw' }));
  return box;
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
      label: row.isbn ? `Edition ${row.isbn}` : (row.closest('.field')?.querySelector('h3')?.textContent.replace(' *', '') ?? 'Duplicate'),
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
  const editions = kind === 'work' ? editionList(target.editions) : undefined;
  const merge = kind === 'new' ? undefined : mergeBox(target);
  const history = key ? await historyBox(target) : undefined;
  const choice = element('select', {}, ...target.languages.map((code) =>
    element('option', { value: code, selected: code === target.language }, languageName(code)),
  ));
  choice.onchange = () => open(`page=${target.link.replace(/\w+$/, choice.value)}`);
  main.replaceChildren(
    element('h1', {}, target.name),
    element('p', { className: 'sub' }, 'Change what is wrong, add what is missing. ', element('a', { href: target.link }, 'Back to the page')),
    ...(target.languages.length > 1 ? [labelled('Language of title, texts and cover', choice)] : []),
    fields,
    ...(editions ? [editions] : []),
    ...(merge ? [merge] : []),
    ...(kind === 'new' ? [deleteBox(target)] : []),
    ...(history ? [history] : []),
    ending((source, note, status) => {
      const found = collected(fields, target, source);
      if (editions) found.push(...editionChanges(editions, target.id, source));
      if (merge?.into) found.push([merge, { kind, id: target.id, field: 'merged_into', value: merge.into }]);
      return submit(found, target.link, target.name, note, status);
    }),
  );
};

const addBook = (title) => {
  const values = title ? [{ field: 'title', value: title }] : [];
  const fields = fieldset('new', values);
  for (const row of fields.querySelectorAll('.value')) {
    row.before.value = '';
    row.start = undefined;
  }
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
  const text = element('textarea', { value: series.summary, rows: 4, placeholder: 'What the series is about, in your own words' });
  const flaw = element('p', { className: 'flaw' });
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
    element('div', { className: 'editor' }, labelled(`Name of the series in ${languageName(series.language)}`, name), labelled('Description', text), flaw),
    list,
    add,
    ending(async (source, note, status) => {
      const base = { kind: 'series', id: series.id, language: series.language, ...(source && { source }) };
      const texts = [['name', name.value.trim(), series.name], ['summary', text.value.trim(), series.summary]];
      const found = texts.flatMap(([field, value, old]) =>
        value === old ? [] : [[name.closest('.editor'), { ...base, field, value, ...(old && { old }) }]],
      );
      for (const row of list.children) {
        const isGone = row.classList.contains('gone');
        const detail = isGone ? '' : row.number.value;
        if (!isGone && !row.isNew && detail === `${row.position}`) continue;
        const edit = { kind: 'work', id: row.work, field: 'series', value: isGone ? '' : series.name, language: series.language };
        if (!row.isNew) edit.old = series.name;
        if (detail) edit.detail = detail;
        if (source) edit.source = source;
        found.push([row, edit]);
      }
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
