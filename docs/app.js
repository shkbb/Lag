const ukrainian = document.documentElement.lang === 'uk';
const durations = ukrainian
  ? ['30 секунд', '1 хвилину', '2 хвилини', '5 хвилин', '10 хвилин', '15 хвилин']
  : ['30 seconds', '1 minute', '2 minutes', '5 minutes', '10 minutes', '15 minutes'];

function markSelected(button) {
  for (const option of button.parentElement.querySelectorAll('button')) {
    option.setAttribute('aria-pressed', String(option === button));
  }
}

for (const button of document.querySelectorAll('[data-index]')) {
  button.addEventListener('click', () => {
    markSelected(button);
    const index = Number(button.dataset.index);
    document.querySelector('#time').textContent = durations[index] + '.';
    document.querySelector('.ruler').style.setProperty('--length', index * 20 + '%');
    if (ukrainian) {
      document.querySelector('h1').firstChild.textContent = index === 1 ? 'Збережи останню' : 'Збережи останні';
    }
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

for (const button of document.querySelectorAll('[data-clip]')) {
  const initial = button.textContent;
  button.addEventListener('click', () => {
    const playing = button.getAttribute('aria-pressed') !== 'true';
    button.setAttribute('aria-pressed', String(playing));
    button.textContent = playing ? (ukrainian ? 'Зупинити демо' : 'Stop demo') : initial;
    button.previousElementSibling.src = 'media/' + button.dataset.clip + (playing ? '.gif' : '.webp');
  });
}
