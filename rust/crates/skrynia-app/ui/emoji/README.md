# Скриня's own emoji

The pictures a space's emoji is picked from (docs/decisions.md, "Several spaces in one window"): Скриня ships
them so an emoji looks the same on every device. They are Noto Emoji by Google, taken from Google's own
distribution (fonts.gstatic.com, `notoemoji/latest/<code>/emoji.svg`), with comments and blank space removed.
`index.json` lists them in the picker's groups: `[group name, [[emoji, file name], …]]`.

License: Apache License 2.0 (https://www.apache.org/licenses/LICENSE-2.0), as the Noto Emoji project states for
its images (https://github.com/googlefonts/noto-emoji). Copyright Google LLC.
