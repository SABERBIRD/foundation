# Тести Скрині: які справді ловлять баги

Сторінка оновлюється сама після кожної перевірки. Жоден тест сам не видаляється: тут лише пропозиції, вирішуєш ти.

## Кандидати на видалення

Поки нема.

Тест потрапить сюди, коли разом: він пройшов щонайменше 100 перевірок за 60 днів чи більше, жодного разу не впав через справжній баг, у його частині програми навмисно зіпсовано не менше 60% можливих місць, і кожну поломку, яку він помітив, помітив ще хтось. Так не потрапить під видалення рідкісний тест, що один береже від втрати файлів.

## Остання перевірка

| Система | Тестів | Впало | Час тестів | Коли |
|---|---|---|---|---|
| Windows | 379 | жоден | 4,3 хв | 2026-12-25 |
| Mac | 381 | 1 | 1,9 хв | 2026-12-25 |
| Linux | 434 | жоден | 5,5 хв | 2026-12-25 |

## Коли тести падали

| Тест | Де | Коли | Що це було |
|---|---|---|---|
| a fresh archive lists models and offers one (app-core) | Mac | 2026-12-25 | справжній баг |
| an old archive moves while it is open (app-core) | Mac | 2026-12-25 | справжній баг |
| the tiny model runs on the processor and other places say why not (device) | Mac | 2026-12-25 | помилка в самому тесті |
| rust and python agree on graphs events things suggestions and series (graphs) | Mac | 2026-12-25 | помилка в самому тесті |
| every part has a plan here (setup) | Mac | 2026-12-25 | справжній баг |

## Навмисні поломки

Ще не було.

## Найповільніші тести

| Тест | Час |
|---|---|
| сценарій вікна S67 | 16,7 с |
| a paused start writes nothing and progress never floods the window (app-core) | 15,9 с |
| random work on three devices ends the same (app-core) | 15,2 с |
| сценарій вікна S20 | 12,1 с |
| сценарій вікна S28 | 12,0 с |
| сценарій вікна S43 | 9,7 с |
| сценарій вікна S47 | 8,3 с |
| what he does in the folder is seen and his labels go along (app-core) | 7,1 с |
| сценарій вікна S63 | 6,9 с |
| back and forward keep every step (app) | 6,7 с |

Усі тести: [all-tests.md](all-tests.md).
