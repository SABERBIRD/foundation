"""Де лежать дані. Код, оригінали й похідне — окремо (architecture.md → Принципи).

Каталог даних (--data або змінна SKRYNIA_DATA):
    <дані>/skrynia.sqlite      база (метадані, мітки, журнал)
    <дані>/Оригінали/          том за замовчуванням: файли за датою, лише для читання
    <дані>/кеш/прев'ю/         похідне, відтворюване, не бекапиться

Інші томи (диски) додаються командою `volume add` — шлях записується в БД як том,
усередині тому шляхи відносні.
"""

import os
from dataclasses import dataclass
from pathlib import Path

DEFAULT_DATA = "скриня-дані"


@dataclass
class Config:
    data: Path

    @property
    def db_path(self) -> Path:
        return self.data / "skrynia.sqlite"

    @property
    def default_volume(self) -> Path:
        return self.data / "Оригінали"

    @property
    def cache(self) -> Path:
        return self.data / "кеш"

    @property
    def previews(self) -> Path:
        return self.cache / "прев'ю"


def load(data: str | None = None) -> Config:
    root = data or os.environ.get("SKRYNIA_DATA") or DEFAULT_DATA
    cfg = Config(Path(root).expanduser().resolve())
    cfg.data.mkdir(parents=True, exist_ok=True)
    cfg.previews.mkdir(parents=True, exist_ok=True)
    return cfg
