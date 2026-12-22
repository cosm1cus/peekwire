# Ресерч: інструменти для дебагу HTTP(S)

Станом на 22.12.2026. Ціни взято з офіційних сторінок. Можливості Rust-проєктів узято з їхніх README, самі програми не запускалися.

## 1. Ринок

| Інструмент | Платформи | Ціна | Що обмежено без оплати |
|---|---|---|---|
| [Proxyman](https://proxyman.com/pricing) | macOS (нативний), Windows/Linux (Electron), iOS, Android | $89 разово, 1 рік оновлень | [2 правила на інструмент, 2 закріплені домени, без вкладок](https://proxyman.com/docs/license); бізнес-тріал 2 тижні |
| [Charles](https://www.charlesproxy.com/buy/) | Windows, macOS, Linux | $50 за ліцензію | Тріал 30 днів |
| [Fiddler Everywhere](https://www.telerik.com/purchase/fiddler) | Windows, macOS, Linux | $7 / $13 / $37 на місяць за користувача (річна оплата) | Правила, breakpoints і composer лише з Pro |
| [Fiddler Classic](https://www.telerik.com/fiddler/fiddler-classic/commercial-use) | Windows | Безкоштовно | З 17.09.2026 лише некомерційне використання |
| [HTTP Toolkit](https://httptoolkit.com/pricing) | Windows, macOS, Linux | Free + Pro (ціна на сторінці не відобразилася) | Автоматичні правила, resend, експорт HAR, upstream proxy |
| [Reqable](https://reqable.com/en-US/pricing) | Десктоп і мобільні | Free + $49.9 на рік | 3 правила на інструмент, 1 сесія, історія 30 днів |
| [mitmproxy](https://docs.mitmproxy.org/stable/overview/features/) | Windows, macOS, Linux | Безкоштовно, MIT | Немає; інтерфейс консольний і веб |
| [whistle](https://github.com/avwo/whistle) | Node.js | Безкоштовно, MIT | Немає; керування текстовими правилами у веб-UI |
| [ProxyPin](https://github.com/wanghongenpin/proxypin) | Windows, macOS, Linux, iOS, Android | Безкоштовно, Apache-2.0 | Немає; Flutter |

**Висновок.** Платні продукти обмежують саме кількість правил, breakpoints, скрипти й експорт. Найсильніший безкоштовний конкурент із GUI — ProxyPin (близько 14,7 тис. зірок), а не Proxyman.

## 2. Проєкти на Rust з тією ж ідеєю

Їх уже кілька, усі молоді: від 0 до 14 зірок.

| Проєкт | Стек | Чого бракує (за README) |
|---|---|---|
| [NovaProxy](https://github.com/novapizza/novaproxy) (MIT) | Tauri 2 + React + hudsucker | Linux-збірки не випускаються, HTTP/3, HTTP/2 з боку клієнта, PAC/NTLM; мобільне підключення не згадане |
| [Librium](https://github.com/Daloshka/Librium) (MIT) | Rust-ядро | Linux, HTTP/3; скрипти й protobuf не згадані |
| [ProxyX](https://github.com/amemiya02/ProxyX) (MIT) | Tauri + React + hyper | Breakpoints, throttling, HTTP/3, збереження сесій |
| [Trawler](https://github.com/lesslucifer/Trawler) (MIT) | Rust | Breakpoints, правила, скрипти, HTTP/3, WebSocket-кадри |
| [Sniffo](https://github.com/alexma01/sniffo) (Apache-2.0) | Tauri 2 + React | Лише macOS |
| [ProxaLens](https://github.com/naufalzhafran/ProxaLens) (ліцензії немає) | Tauri 2 + hudsucker | Лише macOS; breakpoints і скрипти не згадані |
| [Yaromirs-proxy](https://github.com/EwenLoy/Yaromirs-proxy) (MIT) | egui + hyper | Розшифрування HTTPS ще немає |

**NovaProxy найближчий до нашої мети** і вже має breakpoints, скрипти, throttling, protobuf, MCP і прив'язку запиту до програми. Отже, «безкоштовно і на Rust» саме по собі не відрізняє нас від інших.

## 3. Матриця функцій

P0 — перша придатна версія, P1 — паритет із Proxyman/Charles, P2 — перевага.

| Функція | Де є | Пріоритет |
|---|---|---|
| Розшифрування HTTPS, список доменів для SSL | Усі | P0 |
| HTTP/1.1, HTTP/2, WebSocket | Більшість | P0 |
| Системний проксі та кореневий сертифікат в один клік | Proxyman, Charles, Fiddler | P0 |
| Таблиця, дерево доменів, фільтри, пошук | Усі | P0 |
| Перегляд JSON, XML, HTML, зображень, hex, форм, cookies | Усі | P0 |
| Час за фазами: DNS, TCP, TLS, очікування, завантаження | Charles, Proxyman | P0 |
| Repeat, Edit & Repeat, Copy as cURL | Усі | P0 |
| Сесії, HAR імпорт/експорт | Усі | P0 |
| Назва програми, що надіслала запит | Proxyman, Charles | P0 |
| Breakpoints для запиту й відповіді | Proxyman, Charles, HTTP Toolkit | P1 |
| Map Local (файл і папка), Map Remote | Proxyman, Charles, mitmproxy | P1 |
| Rewrite, Block/Allow List, No Caching, DNS Spoofing | Charles, Proxyman | P1 |
| Скрипти JavaScript | Proxyman, ProxyPin, Reqable | P1 |
| Обмеження мережі (throttling) | Charles, Proxyman | P1 |
| Compose і генератор коду | Proxyman, Fiddler, Reqable | P1 |
| GraphQL, gRPC, Protobuf, SSE | Proxyman, Reqable, Fiddler Everywhere | P1 |
| Reverse, SOCKS5 та upstream proxy, клієнтські сертифікати | Charles, Proxyman, mitmproxy | P1 |
| Телефон через QR-код | ProxyPin | P1 |
| Імпорт сесій Charles, Diff, JSONPath/JQ | Proxyman | P1 |
| Термінал і браузер із готовим перехопленням | HTTP Toolkit, Fiddler Everywhere, Proxyman | P1 |
| CLI, headless-режим і MCP | Proxyman, mitmproxy, Reqable | P2 |
| Захоплення без системного проксі, за процесом | mitmproxy, Proxyman (macOS), Fiddler Everywhere | P2 |
| WireGuard-режим для телефонів | mitmproxy | P2 |
| Перехоплення HTTP/3 | mitmproxy; у Charles, Reqable та Rust-проєктів немає | P2 |

## 4. Рушій

| Варіант | За | Проти |
|---|---|---|
| [rama 0.5](https://github.com/plabayo/rama) (MIT/Apache-2.0) | HTTP/1–3, WebSocket, SOCKS5, готові MITM-компоненти для TCP і QUIC | 0.5.0 вийшла 13.12.2026 і ламає API; рекомендований шлях потребує збірки BoringSSL; приклади позначені як «not production ready» |
| [hudsucker 0.25](https://github.com/omjadas/hudsucker) (MIT/Apache-2.0) | Простий, його використовують NovaProxy і ProxaLens | Відкриті issues щодо HTTP/2 з боку клієнта, wss та upstream proxy; HTTP/3 немає |
| Власний на hyper + rustls + h3 | Повний контроль | Найбільше роботи й крайніх випадків |

[mitmproxy_rs](https://github.com/mitmproxy/mitmproxy_rs) (MIT) корисний як зразок захоплення за процесом: WinDivert на Windows, Network Extension на macOS, eBPF на Linux.

## 5. Що не перевірено

Питання щодо `rama` закрито прототипом, результати в [PLAN.md](PLAN.md#стан-m0).

- Швидкість таблиці на 100 тис. запитів у WebKitGTK на Linux: порівнянь не знайшлося.
- Умови LGPL/GPL для постачання WinDivert разом з інсталятором.
