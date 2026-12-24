# Lag privacy policy

*Last updated: 23 December 2026*

Lag is an app for Windows and Linux that records replays of your games on your own PC. It has no accounts and no
servers of its own. The developer does not receive your recordings, your settings or any personal data. Lag sends
anonymous telemetry, described in full below, which can be disabled.

## What stays on your PC

Recordings, screenshots, thumbnails, settings and logs are stored only on your computer, in the folders shown
in Lag's settings. The same applies to usage statistics (saved replays, recording time, most recorded game): they
are kept in `stats.json` next to the settings, are never sent anywhere, and can be reset or disabled in
Settings > General.

## What Lag sends over the internet

- **Update check.** When Lag starts, it asks GitHub (api.github.com) for the latest release of Lag and, if
  there is a newer one, downloads the installer from GitHub. Only the usual request data (your IP address,
  the app's user agent) reaches GitHub, under [GitHub's privacy statement](https://docs.github.com/site-policy/privacy-policies/github-general-privacy-statement).
- **Anonymous telemetry, unless disabled.** Lag sends the following data, once per event: first use of Lag
  (operating system: Windows or Linux; edition: desktop or terminal), and 10, 100, 1000 and 10,000 saved replays.
  Not collected: name, identifiers, games, clips, settings, hardware data.
  The data is sent by downloading an empty file from
  [Lag's telemetry page on GitHub](https://github.com/shkbb/Lag/releases/tag/telemetry), which publicly shows how many
  times each file was downloaded. As with every download, GitHub receives your IP address and the user agent "Lag";
  the developer sees only the totals. Which events were sent is stored on your PC, in `stats.json`.
  To disable: Settings > General > Anonymous telemetry, or `lag-cli config telemetry off` in the terminal. No such
  request is made then. Lag shows a notice about telemetry first, and sends nothing in the first ten minutes after it
  starts.
- **Cloud storage, only if you connect it.** If you connect Google Drive (or another cloud) in Lag's
  settings, Lag uploads the clips you choose to a "Lag" folder in **your own** cloud account, and reads them
  back to show them in your library.

## Google Drive

When you connect Google Drive, Lag asks for:

- `drive.file`: access **only to files Lag itself created** in your Drive (your clips, their thumbnails and
  Lag's library index). Lag cannot see, read or change any other file in your Drive.
- your e-mail address (`openid`, `userinfo.email`), only to show which account is connected.

The sign-in token is stored on your PC, encrypted with Windows (DPAPI) or kept in the keyring of your Linux
desktop, so that only you can use it. It is never sent anywhere except to Google. Disconnecting the account in Lag deletes the token; you can
also revoke Lag's access at any time at [myaccount.google.com/permissions](https://myaccount.google.com/permissions).

Lag's use and transfer of information received from Google APIs adheres to the
[Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy),
including the Limited Use requirements. The data is used only to store and show your own clips; it is not
transferred to anyone, not used for advertising, and not read by people.

## Changes and contact

Changes to this policy are published in this file in the Lag repository. Questions:
[open an issue](https://github.com/shkbb/Lag/issues).

---

# Політика конфіденційності Lag

*Оновлено: 23 грудня 2026*

Lag — програма для Windows і Linux, що записує повтори ваших ігор на вашому ПК. У неї немає облікових записів і
власних серверів. Розробник не отримує ваші записи, налаштування чи будь-які особисті дані. Lag надсилає анонімну
телеметрію, повністю описану нижче; її можна вимкнути.

**Що лишається на ПК:** записи, скріншоти, мініатюри, налаштування й логи зберігаються лише на вашому
комп'ютері, у папках, указаних у налаштуваннях Lag. Так само й статистика використання (збережені повтори, час
запису, найчастіша гра): вона зберігається у `stats.json` поруч із налаштуваннями, нікуди не надсилається, а скинути
чи вимкнути її можна в «Налаштування > Загальні».

**Що Lag надсилає в інтернет:**

- **Перевірка оновлень.** Під час запуску Lag питає в GitHub (api.github.com) про останній випуск і, якщо він
  новіший, завантажує інсталятор з GitHub.
- **Анонімна телеметрія, якщо її не вимкнено.** Lag надсилає такі дані, по одному разу для кожної події: перше
  використання Lag (операційна система: Windows або Linux; версія: віконна або термінальна) та 10, 100, 1000 і
  10 000 збережених повторів. Не збираються: ім'я, ідентифікатори, ігри, кліпи, налаштування, дані про обладнання.
  Дані надсилаються завантаженням порожнього файлу зі
  [сторінки телеметрії Lag на GitHub](https://github.com/shkbb/Lag/releases/tag/telemetry), де всім видно, скільки разів
  завантажено кожен файл. Як і при будь-якому завантаженні, GitHub отримує вашу IP-адресу та назву програми «Lag»;
  розробник бачить лише суми. Які події вже надіслано, записано на вашому ПК у `stats.json`.
  Вимкнути: «Налаштування > Загальні > Анонімна телеметрія» або `lag-cli config telemetry off` у терміналі. Тоді таких
  запитів немає зовсім. Спершу Lag показує повідомлення про телеметрію, а перші десять хвилин після запуску нічого не
  надсилає.
- **Хмара, лише якщо ви її підключили.** Тоді Lag вивантажує вибрані кліпи в папку «Lag» у **вашому власному**
  хмарному акаунті й читає їх звідти, щоб показати в бібліотеці.

**Google Диск.** Lag просить доступ `drive.file`, тобто **лише до файлів, які створив сам Lag** (кліпи,
мініатюри, індекс бібліотеки). Інших файлів вашого Диска Lag не бачить і не змінює. Також Lag отримує вашу
пошту, щоб показати, який акаунт підключено. Токен входу зберігається на вашому ПК, зашифрований засобами
Windows (DPAPI) або у сховищі ключів вашого стола Linux, і надсилається лише в Google. Відключення акаунта в Lag видаляє токен; відкликати доступ можна
будь-коли на [myaccount.google.com/permissions](https://myaccount.google.com/permissions).

Використання даних, отриманих через API Google, відповідає
[Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy),
зокрема вимогам Limited Use: дані потрібні лише для зберігання й показу ваших кліпів, нікому не передаються, не
використовуються для реклами і не читаються людьми.

Питання: [створіть issue](https://github.com/shkbb/Lag/issues).
