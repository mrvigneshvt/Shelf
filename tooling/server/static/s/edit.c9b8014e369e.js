const form = document.querySelector('#editor');
const { page, batch } = form.elements;
const facts = document.querySelector('#facts');
const json = document.querySelector('#batch');
const status = document.querySelector('#status');
const send = form.querySelector('.go');
const address = new URLSearchParams(location.hash.slice(1));
const headers = { Authorization: `Bearer ${address.get('key')}` };
let schema;

const element = (tag, properties = {}, ...children) => {
  const made = Object.assign(document.createElement(tag), properties);
  made.append(...children);
  return made;
};

const labelled = (label, input) => element('label', {}, label, input);

const targetOf = (address) => {
  const found = address.match(/(?:^|\/)([ab])\/(\d+)/);
  return found && { kind: found[1] === 'a' ? 'author' : 'work', id: Number(found[2]) };
};

const rulesOf = (kind) => {
  const rules = schema.$defs[kind].allOf.map((rule) => [
    rule.if.properties.field.const,
    rule.then.properties,
    rule.then.required ?? [],
  ]);
  return new Map(rules.map(([field, ...rule]) => [field, rule]));
};

const inputFor = (name, { enum: options, pattern, examples }, required) => {
  if (options) {
    const choices = options.map((option) => element('option', {}, option));
    return element('select', { name, required }, ...choices);
  }
  const input = element('input', { name, required, autocomplete: 'off' });
  if (pattern) input.pattern = pattern;
  if (examples) input.placeholder = examples[0];
  return input;
};

const describe = (row) => {
  const [properties, required] = row.rules.get(row.field.value);
  const inputs = [labelled('Value', inputFor('value', properties.value, true))];
  if (properties.detail.title) {
    const isRequired = required.includes('detail');
    const label = properties.detail.title + (isRequired ? '' : ' (optional)');
    inputs.push(labelled(label, inputFor('detail', properties.detail, isRequired)));
  }
  if (required.includes('year')) {
    const year = { type: 'number', min: 1, max: 2100, name: 'year', required: true };
    inputs.push(labelled('Year', element('input', year)));
  }
  row.inputs.replaceChildren(...inputs);
};

const addFact = () => {
  const target = targetOf(page.value);
  if (!target) return;
  const rules = rulesOf(target.kind);
  const field = element('select', { name: 'field' });
  for (const [name, [properties]] of rules) {
    field.append(element('option', { value: name }, properties.value.title));
  }
  const last = facts.lastElementChild?.querySelector('[name=source]').value ?? '';
  const source = element('input', {
    name: 'source',
    type: 'url',
    required: true,
    value: last,
    placeholder: 'https://en.wikipedia.org/wiki/…',
  });
  const inputs = element('div', { className: 'fact', style: 'display: contents' });
  const cited = labelled('Page that says so', source);
  cited.className = 'source';
  const flaw = element('p', { className: 'flaw' });
  const row = element('div', { className: 'fact' }, labelled('Field', field), inputs, cited);
  row.append(flaw);
  Object.assign(row, { rules, field, inputs, target });
  field.onchange = () => describe(row);
  describe(row);
  facts.append(row);
};

const read = () => {
  const edits = [...facts.children].map((row) => {
    const value = (name) => row.querySelector(`[name=${name}]`)?.value.trim();
    const edit = { ...row.target, field: value('field'), value: value('value') };
    if (value('detail')) edit.detail = value('detail');
    if (value('year')) edit.year = Number(value('year'));
    return { ...edit, source: value('source') };
  });
  return JSON.stringify({ edits }, null, 2);
};

const retarget = async () => {
  facts.replaceChildren();
  const target = targetOf(page.value);
  if (!target) return;
  addFact();
  const path = target.kind === 'author' ? 'authors' : 'works';
  const response = await fetch(`/api/v1/${path}/${target.id}`);
  if (!response.ok) return;
  const { title, name } = await response.json();
  document.querySelector('h1').textContent = `Add missing facts: ${title ?? name}`;
};

const hash = async (text) => {
  const bytes = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text));
  return Array.from(new Uint8Array(bytes), (byte) =>
    byte.toString(16).padStart(2, '0'),
  ).join('');
};

const solved = (work, bits) =>
  new Promise((resolve, reject) => {
    const worker = new Worker(form.dataset.solver);
    worker.onerror = reject;
    worker.onmessage = ({ data }) => {
      worker.terminate();
      resolve(data);
    };
    worker.postMessage({ work, bits });
  });

const show = ({ errors }) => {
  const unplaced = errors.filter(({ index, message }) => {
    const row = json.open ? undefined : facts.children[index];
    if (row) row.querySelector('.flaw').textContent = message;
    return !row;
  });
  const lines = unplaced.map(({ index, message }) =>
    index === undefined ? message : `Fact ${index + 1}: ${message}`,
  );
  status.textContent = lines.join('. ') || 'Nothing was added yet, see above.';
};

const submit = async () => {
  for (const flaw of facts.querySelectorAll('.flaw')) flaw.textContent = '';
  const text = json.open ? batch.value : read();
  status.textContent = 'Checking your browser…';
  const challenge = await (await fetch('/edits/challenge', { headers })).json();
  if (challenge.errors) return show(challenge);
  const { token, bits } = challenge;
  const counter = await solved(await hash(token + text), bits);
  status.textContent = 'Reading your sources…';
  const response = await fetch('/edits', {
    method: 'POST',
    headers: { ...headers, 'Content-Type': 'application/json' },
    body: JSON.stringify({ token, counter, batch: text }),
  });
  const answer = await response.json();
  if (!response.ok) return show(answer);
  const links = answer.links.map((link) => element('a', { href: link }, link));
  status.replaceChildren('Added, thank you! ', ...links.flatMap((link) => [link, ' ']));
  facts.replaceChildren();
  addFact();
};

form.onsubmit = async (event) => {
  event.preventDefault();
  send.disabled = true;
  try {
    await submit();
  } catch {
    status.textContent = 'That did not work, please try again.';
  }
  send.disabled = false;
};

document.querySelector('#more').onclick = addFact;
page.onchange = retarget;
json.ontoggle = () => {
  if (json.open) batch.value = read();
  form.noValidate = json.open;
};

if (address.has('key')) {
  schema = await (await fetch('/edit.schema.json')).json();
  document.querySelector('#closed').remove();
  form.hidden = false;
  page.value = address.get('page') ?? '';
  retarget();
}
