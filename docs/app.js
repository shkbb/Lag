function markSelected(button) {
  for (const option of button.parentElement.querySelectorAll('button')) {
    option.setAttribute('aria-pressed', String(option === button));
  }
}

for (const button of document.querySelectorAll('[data-index]')) {
  button.addEventListener('click', () => {
    markSelected(button);
    const index = Number(button.dataset.index);
    document.querySelector('h1 span').textContent = button.dataset.lead;
    document.querySelector('#time').textContent = button.dataset.time;
    document.querySelector('.ruler').style.setProperty('--length', index * 20 + '%');
  });
}

for (const button of document.querySelectorAll('[data-theme]')) {
  button.addEventListener('click', () => {
    markSelected(button);
    const theme = button.dataset.theme;
    document.documentElement.dataset.look = theme;
    const src = 'media/' + theme + '.webp';
    document.querySelector('#library').src = src;
    document.querySelector('#zoom').href = src;
  });
}

const menu = document.querySelector('.languages');
const toggle = menu.querySelector('summary');
menu.addEventListener('click', event => {
  const link = event.target.closest('[data-lang]');
  if (!link || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return;
  const code = link.dataset.lang;
  const url = new URL(link.href);
  url.search = location.search;
  url.hash = location.hash;
  link.href = url.href;
  try {
    if (code) localStorage.setItem('lag.language', code);
    else localStorage.removeItem('lag.language');
  } catch {
    // Direct links still work if the browser blocks local storage.
  }
  menu.open = false;
});
document.addEventListener('click', event => {
  if (!menu.contains(event.target)) menu.open = false;
});
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && menu.open) {
    menu.open = false;
    toggle.focus();
  }
});
menu.addEventListener('focusout', event => {
  if (event.relatedTarget && !menu.contains(event.relatedTarget)) menu.open = false;
});
