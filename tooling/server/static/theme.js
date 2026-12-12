const root = document.documentElement;
const light = document.querySelector('#light');
const system = matchMedia('(prefers-color-scheme: light)');
let darkReader = false;
let chosen;

try {
  chosen = localStorage.theme;
} catch {}

const lockDarkReader = () => {
  const lock = Object.assign(document.createElement('meta'), { name: 'darkreader-lock' });
  darkReader = true;
  document.head.append(lock);
};

const apply = () => {
  if (!darkReader && root.dataset.darkreaderScheme === 'dark') lockDarkReader();

  const preferred = system.matches && !darkReader ? 'light' : 'dark';
  const theme = chosen ?? preferred;
  root.dataset.theme = theme;
  light.media = theme === 'light' ? 'all' : 'not all';

  for (const source of document.querySelectorAll('source[data-theme]')) {
    const active = source.dataset.theme === theme;
    source.media = active ? (source.dataset.media ?? 'all') : 'not all';
  }
};

const toggle = () => {
  chosen = root.dataset.theme === 'light' ? 'dark' : 'light';
  apply();

  try {
    localStorage.theme = chosen;
  } catch {}
};

apply();
system.addEventListener('change', apply);
document.addEventListener('DOMContentLoaded', apply);
document.addEventListener('click', (event) => event.target.closest('.theme') && toggle());
new MutationObserver(apply).observe(root, { attributeFilter: ['data-darkreader-scheme'] });
