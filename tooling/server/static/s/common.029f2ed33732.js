const address = new URLSearchParams(location.hash.slice(1));
if (address.has('key')) {
  localStorage.editKey = address.get('key');
  address.delete('key');
  history.replaceState(null, '', `${location.pathname}#${address}`);
}

export const parameters = address;

/** A link with a key that is opened while the page is open signs in too. */
addEventListener('hashchange', () => {
  if (new URLSearchParams(location.hash.slice(1)).has('key')) location.reload();
});

export const key = localStorage.editKey ?? '';

export const element = (tag, properties = {}, ...children) => {
  const made = Object.assign(document.createElement(tag), properties);
  made.append(...children.filter((child) => child !== undefined));
  return made;
};

/** For those with the key: that this browser has it, and how to forget it. */
export const signedIn = () => {
  const forget = element('button', { type: 'button', className: 'quiet' }, 'Sign out');
  forget.onclick = () => {
    localStorage.removeItem('editKey');
    location.reload();
  };
  const review = element('a', { href: '/review' }, 'Review suggestions');
  return element('p', { className: 'muted' }, 'Signed in as reviewer. ', review, ' ', forget);
};

const names = new Intl.DisplayNames(['en'], { type: 'language' });
export const languageName = (code) => (code ? names.of(code) : '');

/** Answers of the server, whose refusals have a list of `errors`. */
export const ask = async (path, body, type = 'application/json') => {
  const headers = key ? { Authorization: `Bearer ${key}` } : {};
  if (body) headers['Content-Type'] = type;
  const response = await fetch(path, { method: body ? 'POST' : 'GET', headers, body });
  const answer = await response.json().catch(() => ({}));
  if (response.ok) return answer;
  const errors = answer.errors ?? [{ message: 'That did not work, please try again.' }];
  throw Object.assign(new Error(errors[0].message), { errors });
};

const hash = async (data) => {
  const bytes = await crypto.subtle.digest('SHA-256', data);
  const digits = Array.from(new Uint8Array(bytes), (byte) =>
    byte.toString(16).padStart(2, '0'),
  );
  return digits.join('');
};

const textHash = (text) => hash(new TextEncoder().encode(text));

const solved = (work, bits) =>
  new Promise((resolve, reject) => {
    const worker = new Worker('/s/pow.86b8022dce2a.js');
    worker.onerror = reject;
    worker.onmessage = ({ data }) => {
      worker.terminate();
      resolve(data);
    };
    worker.postMessage({ work, bits });
  });

const puzzle = async (text) => {
  const { token, bits } = await ask('/edits/challenge');
  return { token, counter: await solved(await textHash(token + text), bits) };
};

export const sendBatch = async (edits, note = '') => {
  const batch = JSON.stringify(note ? { edits, note } : { edits });
  return ask('/edits', JSON.stringify({ ...(await puzzle(batch)), batch }));
};

/** Makes photos of phones small before they are sent. */
export const sendImage = async (file) => {
  const image = await createImageBitmap(file);
  const scale = Math.min(1, 1600 / Math.max(image.width, image.height));
  const canvas = element('canvas', {
    width: Math.round(image.width * scale),
    height: Math.round(image.height * scale),
  });
  canvas.getContext('2d').drawImage(image, 0, 0, canvas.width, canvas.height);
  const blob = await new Promise((done) => canvas.toBlob(done, 'image/jpeg', 0.92));
  const { token, counter } = await puzzle(await hash(await blob.arrayBuffer()));
  const answer = await ask(`/edits/image?token=${token}&counter=${counter}`, blob, blob.type);
  const small = element('canvas', { width: 120, height: (120 * canvas.height) / canvas.width });
  small.getContext('2d').drawImage(canvas, 0, 0, small.width, small.height);
  return { name: answer.image, preview: small.toDataURL('image/jpeg', 0.7) };
};

/** What was sent from this browser. Nobody else sees it. */
export const own = {
  all: () => JSON.parse(localStorage.ownEdits ?? '[]'),
  save: (sent) => {
    localStorage.ownEdits = JSON.stringify(sent.slice(-200));
  },
  add: (entry) => {
    own.save([...own.all(), { ...entry, time: Date.now() }]);
    localStorage.ownCount = own.count() + entry.edits.length;
  },
  count: () => Number(localStorage.ownCount ?? 0),
};

const COLORS = ['#f0a85a', '#9c3413', '#1f3a2e', '#6a8caf', '#efe6dc', '#c9577a'];

export const celebrate = () => {
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return;
  const canvas = element('canvas', {
    className: 'confetti',
    width: innerWidth,
    height: innerHeight,
  });
  document.body.append(canvas);
  const context = canvas.getContext('2d');
  const pieces = Array.from({ length: 160 }, (_, index) => ({
    x: innerWidth / 2,
    y: innerHeight * 0.7,
    right: (Math.random() - 0.5) * 18,
    down: -8 - Math.random() * 14,
    turn: Math.random() * 6,
    color: COLORS[index % COLORS.length],
  }));
  const start = performance.now();
  const draw = (now) => {
    context.clearRect(0, 0, canvas.width, canvas.height);
    for (const piece of pieces) {
      piece.x += piece.right;
      piece.y += piece.down;
      piece.down += 0.35;
      piece.right *= 0.99;
      context.save();
      context.translate(piece.x, piece.y);
      context.rotate(piece.turn + now / 200);
      context.fillStyle = piece.color;
      context.fillRect(-5, -3, 10, 6);
      context.restore();
    }
    if (now - start < 3000) requestAnimationFrame(draw);
    else canvas.remove();
  };
  requestAnimationFrame(draw);
};
