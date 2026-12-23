# Порівняння способів групування (дослідження, 2026-12-23)

Тільки вимірювання. У програму нічого не йде.

1. `cd rust && EXPORT=/tmp/cl cargo run --release -p skrynia-graphs --example graphs_quality`
   — вивантажує 3 тестові архіви (364 файли, 61 зйомка): правильні відповіді, групи Скрині, вигляд кожного
   файлу й імовірність Скрині для кожної пари.
2. `pip install numpy scipy scikit-learn igraph leidenalg networkx`
3. `python -I research/clustering/compare.py /tmp/cl ABCHS > result.txt` (≈6 хв).

Висновки: `/mnt/project-files/notes/clustering-compare.md` (копія — `findings.md` тут). Вивід прогону: `result.txt`.
