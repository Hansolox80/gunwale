# Third-party notices

Gunwale's own code is under the [MIT License](LICENSE). The parts below are not:
they are under the Mozilla Public License 2.0, whose text is at
<https://mozilla.org/MPL/2.0/>.

## Libraries built into the program, unmodified

The source code of each one, at the version used, can be downloaded from the page
given here. The versions of a release are in the `Cargo.lock` file of its source
code, at <https://github.com/Hansolox80/gunwale>.

| Library | Used for | Source code |
| --- | --- | --- |
| `adblock` | Ad and tracker blocker | <https://crates.io/crates/adblock> |
| `cssparser`, `cssparser-macros` | Reading the selectors of filter lists | <https://crates.io/crates/cssparser>, <https://crates.io/crates/cssparser-macros> |
| `selectors` | Reading the selectors of filter lists | <https://crates.io/crates/selectors> |
| `dtoa-short` | Needed by `cssparser` | <https://crates.io/crates/dtoa-short> |
| `option-ext` | Needed by `directories`, which finds the profile folder | <https://crates.io/crates/option-ext> |

## Data built into the program, modified

`filters/public_suffixes.txt` comes from the [Public Suffix List](https://publicsuffix.org/list/).
The file itself says what was changed and stays under the MPL 2.0. It is in the
source code of every release, at the address above.
