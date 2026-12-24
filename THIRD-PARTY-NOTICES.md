# Third-party notices

Gunwale's own code is under the [MIT License](LICENSE). The parts below are not:
they are under the Mozilla Public License 2.0, whose text is at
<https://mozilla.org/MPL/2.0/>, except for the last one, which comes with its own.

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

## Declarations built into the Linux program, modified

`src/platform/linux_egl.c` declares two structures of `glvnd/libeglabi.h`, from
[libglvnd](https://gitlab.freedesktop.org/glvnd/libglvnd), shortened and with
other names:

> Copyright (c) 2013, NVIDIA CORPORATION.
>
> Permission is hereby granted, free of charge, to any person obtaining a copy of
> this software and/or associated documentation files (the "Materials"), to deal in
> the Materials without restriction, including without limitation the rights to use,
> copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the
> Materials, and to permit persons to whom the Materials are furnished to do so,
> subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included unaltered
> in all copies or substantial portions of the Materials. Any additions, deletions,
> or changes to the original source files must be clearly indicated in accompanying
> documentation.
>
> THE MATERIALS ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
> FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
> COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN
> AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION
> WITH THE MATERIALS OR THE USE OR OTHER DEALINGS IN THE MATERIALS.
