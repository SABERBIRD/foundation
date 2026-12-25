# Тести Скрині: які справді ловлять баги

Сторінка оновлюється сама після кожної перевірки. Жоден тест сам не видаляється: тут лише пропозиції, вирішуєш ти.

## Кандидати на видалення

Поки нема.

Тест потрапить сюди, коли разом: він пройшов щонайменше 100 перевірок за 60 днів чи більше, жодного разу не впав через справжній баг, у його частині програми навмисно зіпсовано не менше 60% можливих місць, і кожну поломку, яку він помітив, помітив ще хтось. Так не потрапить під видалення рідкісний тест, що один береже від втрати файлів.

## Остання перевірка

| Система | Тестів | Впало | Час тестів | Коли |
|---|---|---|---|---|
| Windows | 377 | жоден | 5,7 хв | 2026-12-25 |
| Mac | 379 | 5 | 1,4 хв | 2026-12-25 |
| Linux | 432 | жоден | 5,4 хв | 2026-12-25 |

## Коли тести падали

| Тест | Де | Коли | Що це було |
|---|---|---|---|
| a fresh archive lists models and offers one (app-core) | Mac | 2026-12-25 | ще не виправлено |
| an old archive moves while it is open (app-core) | Mac | 2026-12-25 | ще не виправлено |
| the tiny model runs on the processor and other places say why not (device) | Mac | 2026-12-25 | ще не виправлено |
| rust and python agree on graphs events things suggestions and series (graphs) | Mac | 2026-12-25 | ще не виправлено |
| every part has a plan here (setup) | Mac | 2026-12-25 | ще не виправлено |

## Навмисні поломки

Ще не було.

## Найповільніші тести

| Тест | Час |
|---|---|
| сценарій вікна S67 | 16,8 с |
| a paused start writes nothing and progress never floods the window (app-core) | 16,2 с |
| random work on three devices ends the same (app-core) | 14,4 с |
| сценарій вікна S20 | 12,1 с |
| сценарій вікна S28 | 12,1 с |
| сценарій вікна S43 | 9,7 с |
| back and forward keep every step (app) | 9,5 с |
| сценарій вікна S47 | 8,3 с |
| what he does in the folder is seen and his labels go along (app-core) | 7,2 с |
| сценарій вікна S63 | 6,9 с |

Усі тести: [all-tests.md](all-tests.md).
