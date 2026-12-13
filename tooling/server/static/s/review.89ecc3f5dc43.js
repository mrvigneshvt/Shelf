import { ask, celebrate, element, key, languageName, signedIn } from '/s/common.029f2ed33732.js';

const main = document.querySelector('#review');
const decide = (decision) => ask('/edits/queue', JSON.stringify(decision));
const button = (text, onclick, className = 'button') =>
  element('button', { type: 'button', className, onclick }, text);
const CHECKS = { proven: 'The source says so', doubtful: 'Not found at the source', open: '' };

const picture = async (name) => {
  const headers = { Authorization: `Bearer ${key}` };
  const response = await fetch(`/edits/image/${name}`, { headers });
  if (!response.ok) return element('p', { className: 'flaw' }, 'The image is gone.');
  const reader = new FileReader();
  const blob = await response.blob();
  await new Promise((done) => {
    reader.onload = done;
    reader.readAsDataURL(blob);
  });
  return element('img', { src: reader.result, width: 200, alt: 'Suggested image' });
};

const isLink = (address) => /^https:\/\//.test(address ?? '');

const editRow = (edit, about, check) => {
  const isImage = ['cover', 'photo'].includes(edit.field);
  const isLong = edit.value.length > 80;
  const value = element(isLong ? 'textarea' : 'input', { value: edit.value, rows: 6, hidden: isImage || !edit.value });
  value.ariaLabel = 'New value';
  const take = element('input', { type: 'checkbox', checked: check !== 'doubtful' });
  take.ariaLabel = 'Take this change';
  const details = [edit.detail, edit.year, languageName(edit.language)].filter(Boolean).join(' · ');
  const field = element('b', {}, edit.field.replaceAll('_', ' '));
  const name = about && edit.kind !== 'new' ? element('a', { href: about.link, target: '_blank' }, about.name) : 'New book';
  const row = element(
    'div',
    { className: 'value' },
    element('p', {}, take, ' ', name, ' · ', field, details && ` · ${details}`),
    ...(edit.old ? [element('del', {}, edit.old)] : []),
    ...(edit.value ? [value] : [element('p', {}, 'Removes this')]),
  );
  if (isImage && edit.value) picture(edit.value).then((image) => row.append(image));
  const facts = element('p', { className: `muted ${check}` }, CHECKS[check] ?? '');
  if (isLink(edit.source)) {
    const source = { href: edit.source, target: '_blank', rel: 'noopener noreferrer' };
    facts.append(CHECKS[check] ? ': ' : '', element('a', source, edit.source));
  }
  row.append(facts);
  return Object.assign(row, {
    taken: () => (take.checked ? { ...edit, value: isImage ? edit.value : value.value.trim() } : undefined),
  });
};

const card = (suggestion) => {
  const { batch, editor, note, edits, about, checks, added } = suggestion;
  const rows = edits.map((edit, index) => editRow(edit, about[index], checks[index]));
  const status = element('p', { className: 'flaw' });
  const run = (decision, isGood) => async () => {
    status.textContent = '';
    try {
      await decide(decision());
      if (isGood) celebrate();
      await show();
    } catch (error) {
      const lines = (error.errors ?? []).map(({ index, message }) =>
        index === undefined ? message : `${index + 1}. ${message}`,
      );
      status.textContent = lines.join(' · ') || error.message;
    }
  };
  const taken = () => rows.map((row) => row.taken()).filter(Boolean);
  return element(
    'section',
    { className: 'field' },
    element('p', { className: 'muted' }, `${new Date(added * 1000).toLocaleString()} · ${editor}`),
    ...(note ? [element('blockquote', {}, note)] : []),
    ...rows,
    element(
      'p',
      { className: 'actions' },
      button('Accept', run(() => ({ take: { batch, edits: taken() } }), true), 'button go'),
      button('Reject', run(() => ({ take: { batch, edits: [] } }))),
      button('Reject all of this sender', run(() => ({ drop: { editor } })), 'quiet'),
    ),
    status,
  );
};

const recentRow = ({ batch, field, value, old, about }) => {
  const undo = button('Undo', async () => {
    await decide({ undo: { batch } });
    await show();
  }, 'quiet');
  const link = about ? element('a', { href: about.link }, about.name) : '';
  return element('li', {}, link, ` · ${field}: ${(value || `removed ${old}`).slice(0, 120)} `, undo);
};

const show = async () => {
  if (!key) {
    main.append(element('p', {}, 'Open this page once with your key: /review#key=…'));
    return;
  }
  const { waiting, recent } = await ask('/edits/queue');
  const order = ({ checks }) => checks.filter((check) => check === 'doubtful').length;
  waiting.sort((one, other) => order(one) - order(other));
  main.replaceChildren(
    signedIn(),
    element('h1', {}, waiting.length ? `${waiting.length} waiting` : 'All done'),
    ...waiting.map(card),
    element('h2', {}, 'Recently changed'),
    element('ul', {}, ...recent.map(recentRow)),
  );
};

show().catch((error) => {
  main.append(...(key ? [signedIn()] : []), element('p', { className: 'flaw' }, error.message));
});
