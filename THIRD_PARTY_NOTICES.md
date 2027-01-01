# Third-Party Notices

Aries reuses, adapts, and is inspired by open-source software listed below.
These notices and license texts are retained independently of any reference copies.

## Copied and Adapted Code

### DeskDive (MIT OR Apache-2.0)
Source: https://github.com/lymvista/DeskDive
Used for: Windows desktop capture/input/UIA/launcher, layered click-through HUD,
tray icon, named-pipe daemon IPC, private ACL filesystem helper, Job Object
subprocess supervisor, control owner, policy gate, model adapters, MCP server,
CLI, diagnostics, and logging.

```text
MIT License

Copyright (c) 2026 DeskDive contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

(Apache-2.0 alternative text appears at the end of this file.)

### Freefall (MIT)
Source: https://github.com/walidboulanouar/freefall
Used for: ported design ideas and concepts (instant command grammar, streaming
line-command parser, stream deduplication guard, kill switch, safety rules,
main menu sidebar/popover/settings/history layout, Google Gemini Decisions API
adapter, ChatGPT/Codex CLI status detection, local STT model catalog,
per-app notes store, autonomous prompt guidance, and stuck-task recovery concepts).

```text
MIT License

Copyright (c) 2026 Freefall contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

### Benson (MIT)
Source: https://github.com/Kenvero/Benson (local reference copy under `reference/benson`)
Used for: Windows UI design and feature adaptations ported natively to Rust + Slint
(concentric-ring mark & motions, live caption fitting, ink halo/stroke-draw model,
tick/cross feedback badge, schedule manager card, searchable model picker,
update card & auto-update question, launch-at-login helper, adaptive typewriter
reply card, command bar history & undo chip, dynamic tray status dots, local
privacy shield & secret redactor (`PrivacyAppList.cs`, `PrivacyRedactor.cs`),
session persistence hygiene (`ConversationMemory.cs`), live caption redaction
& ellipsis trim (`LiveCaption.cs`), and OpenAI SIWC `pending_client_id`
retry/reset state machine (`ChatGPTOAuth.swift`),
state-graph loop breaker, stuck policy, tool-call repair concepts,
HTTP/TLS pooling and throttled HEAD pre-warming (`LlmNetworking.cs`),
adaptive screenshot sizing and JPEG quality policy (`ScreenshotPolicy.cs`),
incremental JSON action/speech stream scanners (`StreamingActionScanner.cs`,
`StreamingSayScanner.cs`), dynamic turn reasoning/effort policy and word-count
helpers (`TurnReasoningPolicy.cs`, `OnScreenLabelSearch.cs`), parallel turn-prep
pattern (`JarvisOrchestrator.cs`), and setup/settings UX patterns).

```text
MIT License

Copyright (c) 2026 Kenvero

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Upstream Design and Protocol Credits (via DeskDive)

- **opendyv** — Copyright 2026 Paul Otto (https://github.com/OttoOps/opendyv) — Streaming control protocol. Apache-2.0.
- **open-skydive** — Copyright (c) 2026 The Open Skydive contributors (https://github.com/Rikinshah787/open-skydive) — Live audio, video and local control. MIT OR Apache-2.0.
- **OPENDIVE** — (https://github.com/the-ternellius/OPENDIVE) — Planning and motor separation. Apache-2.0 portions only (GPL-licensed `asr/` helper excluded).
- **Steelman-Labs/dexter** — (https://github.com/Steelman-Labs/dexter) — Visual motor observations and timed pointer actions. Apache-2.0.

### open-skydive (MIT)
```text
MIT License

Copyright (c) 2026 The Open Skydive contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Original Aries Assets

- **Brand logo & icon** (`assets/aries.svg`, `assets/aries.ico`) — Original geometric vector artwork created for Aries. License: MIT OR Apache-2.0.
- **UI icons & cursor** (`assets/ui/icons/*.svg`, `assets/ui/cursor/*.svg`) — 37 original 24×24 single-color geometric vector icons and 3 Aries overlay cursor SVGs preserving the `assets/aries.svg` silhouette (MIT OR Apache-2.0):
  - Core/status/voice (37): `activity`, `alert-circle`, `check-circle`, `chevron-right`, `clock`, `cloud`, `cpu`, `database`, `dismiss`, `download`, `edit`, `home`, `info`, `key`, `laptop`, `lock`, `maximize`, `mic`, `mic-error`, `mic-listening`, `mic-muted`, `mic-transcribing`, `minimize`, `moon`, `pause`, `play`, `refresh`, `search`, `send`, `settings`, `shield-alert`, `shield-check`, `sliders`, `sparkle`, `stop`, `sun`, `trash`.
  - Overlay cursor (3): `cursor/aries_cursor.svg`, `cursor/aries_cursor_glow.svg`, `cursor/aries_cursor_click.svg`.

## Third-Party UI Icons

### `rust-ui/ui` `crates/icons` (MIT) & Lucide (ISC)
Sources: https://github.com/rust-ui/ui (`crates/icons`), https://lucide.dev/
Used for: 30 standalone 24×24 stroke SVGs in `assets/ui/icons/`, restyled into the Aries stacked-depth luminous style: `arrow-down`, `arrow-up`, `bell`, `bot`, `check`, `chevron-down`, `chevron-left`, `chevron-up`, `code`, `command`, `copy`, `external-link`, `eye`, `eye-off`, `file-text`, `folder`, `history`, `image`, `loader-circle`, `menu`, `minus`, `panel-left`, `paperclip`, `pin`, `plus`, `shield`, `square`, `terminal`, `upload`, `zap`.

```text
MIT License

Copyright (c) 2025 Max Wells

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

```text
ISC License

Copyright (c) for portions of Lucide are held by Cole Bemis 2013-2022 as part of
Feather (MIT). All other copyright (c) for Lucide are held by Lucide
Contributors 2022.

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH
REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND
FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT,
INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM
LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR
OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
PERFORMANCE OF THIS SOFTWARE.
```

## Key Bundled / Transitive Rust Dependencies (via DeskDive)

- **slint 1.19.1 / slint-build 1.19.1** — Copyright (c) SixtyFPS GmbH (https://slint.dev, https://github.com/slint-ui/slint) — Chosen license: `LicenseRef-Slint-Royalty-free-2.0` (also available under `GPL-3.0-only` or `LicenseRef-Slint-Software-3.0`). Used for Aries's native desktop UI (command bar, main window, confirmation prompt, first-run wizard). Attribution: Aries displays a visible "Built with Slint" / `AboutSlint` notice in the Settings / About view.
- **tiny-skia 0.12.0** — Copyright (c) 2011 Google Inc.; Copyright (c) 2020 Yevhenii Reizner (https://github.com/linebender/tiny-skia) — BSD-3-Clause.
- **hyper-util 0.1.22** — Copyright (c) 2023-2025 Sean McArthur (https://github.com/hyperium/hyper-util) — MIT.
- **self_cell 1.3.0** — (https://github.com/Voultapher/self_cell) — Apache-2.0 (via cosmic-text).
- **r-efi 7.2.0** — (https://github.com/r-efi/r-efi) — Apache-2.0.

### tiny-skia (BSD-3-Clause)
```text
Copyright (c) 2011 Google Inc. All rights reserved.
Copyright (c) 2020 Yevhenii Reizner All rights reserved.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are
met:

  * Redistributions of source code must retain the above copyright
    notice, this list of conditions and the following disclaimer.

  * Redistributions in binary form must reproduce the above copyright
    notice, this list of conditions and the following disclaimer in
    the documentation and/or other materials provided with the
    distribution.

  * Neither the name of the copyright holder nor the names of its
    contributors may be used to endorse or promote products derived
    from this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
"AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT
OWNER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
(INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

### hyper-util (MIT)
```text
Copyright (c) 2023-2025 Sean McArthur

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.
```

## Licensing Notes for Maintainers & Contributors

- **Project license (`MIT OR Apache-2.0`):** Original Aries code and original Aries vector assets are dual-licensed under `LICENSE-MIT` and `LICENSE-APACHE` at the repository root.
- **Upstream permissive notices:** Code and ideas adapted from MIT-licensed projects (`Freefall`, `Benson`, `rust-ui/ui`), ISC-licensed icons (`Lucide`), BSD-3-Clause crates (`tiny-skia`), and Apache-2.0-only upstream credits (`opendyv`, `OPENDIVE` excluding GPL `asr/`, `Steelman-Labs/dexter`) retain their original copyright and license notices above. Downstream redistributors selecting either MIT or Apache-2.0 for Aries must continue to preserve these third-party notices.
- **Slint runtime (`LicenseRef-Slint-Royalty-free-2.0`):** Compiled Aries binaries link `slint` `1.19.1` under its Royalty-free license (alternative options: `GPL-3.0-only` or `LicenseRef-Slint-Software-3.0`). Before distributing commercial or closed-source builds, review https://slint.dev/licensing and confirm the attribution requirements are satisfied.
- **Open items for legal/maintainer review:** Verify per-file copyright headers in files directly adapted from DeskDive/Freefall/Benson (e.g., `src/privacy_shield.rs`) and confirm whether Slint's About/attribution text in `ui/main_window.slint` should be updated to display an explicit "Built with Slint" notice or `AboutSlint` dialog.
- **Note on `assets/ui/ASSETS.md`:** Detailed icon provenance was previously duplicated in `assets/ui/ASSETS.md` (currently absent from the working tree); the complete icon attribution list is retained directly above.

## Apache License, Version 2.0
Applies to DeskDive (when chosen under Apache-2.0), opendyv, open-skydive,
OPENDIVE, Steelman-Labs/dexter, self_cell, and r-efi.

```text
Apache License
                           Version 2.0, January 2004
                        http://www.apache.org/licenses/

   TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION

   1. Definitions.

      "License" shall mean the terms and conditions for use, reproduction,
      and distribution as defined by Sections 1 through 9 of this document.

      "Licensor" shall mean the copyright owner or entity authorized by
      the copyright owner that is granting the License.

      "Legal Entity" shall mean the union of the acting entity and all
      other entities that control, are controlled by, or are under common
      control with that entity. For the purposes of this definition,
      "control" means (i) the power, direct or indirect, to cause the
      direction or management of such entity, whether by contract or
      otherwise, or (ii) ownership of fifty percent (50%) or more of the
      outstanding shares, or (iii) beneficial ownership of such entity.

      "You" (or "Your") shall mean an individual or Legal Entity
      exercising permissions granted by this License.

      "Source" form shall mean the preferred form for making modifications,
      including but not limited to software source code, documentation
      source, and configuration files.

      "Object" form shall mean any form resulting from mechanical
      transformation or translation of a Source form, including but
      not limited to compiled object code, generated documentation,
      and conversions to other media types.

      "Work" shall mean the work of authorship, whether in Source or
      Object form, made available under the License, as indicated by a
      copyright notice that is included in or attached to the work
      (an example is provided in the Appendix below).

      "Derivative Works" shall mean any work, whether in Source or Object
      form, that is based on (or derived from) the Work and for which the
      editorial revisions, annotations, elaborations, or other modifications
      represent, as a whole, an original work of authorship. For the purposes
      of this License, Derivative Works shall not include works that remain
      separable from, or merely link (or bind by name) to the interfaces of,
      the Work and Derivative Works thereof.

      "Contribution" shall mean any work of authorship, including
      the original version of the Work and any modifications or additions
      to that Work or Derivative Works thereof, that is intentionally
      submitted to Licensor for inclusion in the Work by the copyright owner
      or by an individual or Legal Entity authorized to submit on behalf of
      the copyright owner. For the purposes of this definition, "submitted"
      means any form of electronic, verbal, or written communication sent
      to the Licensor or its representatives, including but not limited to
      communication on electronic mailing lists, source code control systems,
      and issue tracking systems that are managed by, or on behalf of, the
      Licensor for the purpose of discussing and improving the Work, but
      excluding communication that is conspicuously marked or otherwise
      designated in writing by the copyright owner as "Not a Contribution."

      "Contributor" shall mean Licensor and any individual or Legal Entity
      on behalf of whom a Contribution has been received by Licensor and
      subsequently incorporated within the Work.

   2. Grant of Copyright License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      copyright license to reproduce, prepare Derivative Works of,
      publicly display, publicly perform, sublicense, and distribute the
      Work and such Derivative Works in Source or Object form.

   3. Grant of Patent License. Subject to the terms and conditions of
      this License, each Contributor hereby grants to You a perpetual,
      worldwide, non-exclusive, no-charge, royalty-free, irrevocable
      (except as stated in this section) patent license to make, have made,
      use, offer to sell, sell, import, and otherwise transfer the Work,
      where such license applies only to those patent claims licensable
      by such Contributor that are necessarily infringed by their
      Contribution(s) alone or by combination of their Contribution(s)
      with the Work to which such Contribution(s) was submitted. If You
      institute patent litigation against any entity (including a
      cross-claim or counterclaim in a lawsuit) alleging that the Work
      or a Contribution incorporated within the Work constitutes direct
      or contributory patent infringement, then any patent licenses
      granted to You under this License for that Work shall terminate
      as of the date such litigation is filed.

   4. Redistribution. You may reproduce and distribute copies of the
      Work or Derivative Works thereof in any medium, with or without
      modifications, and in Source or Object form, provided that You
      meet the following conditions:

      (a) You must give any other recipients of the Work or
          Derivative Works a copy of this License; and

      (b) You must cause any modified files to carry prominent notices
          stating that You changed the files; and

      (c) You must retain, in the Source form of any Derivative Works
          that You distribute, all copyright, patent, trademark, and
          attribution notices from the Source form of the Work,
          excluding those notices that do not pertain to any part of
          the Derivative Works; and

      (d) If the Work includes a "NOTICE" text file as part of its
          distribution, then any Derivative Works that You distribute must
          include a readable copy of the attribution notices contained
          within such NOTICE file, excluding those notices that do not
          pertain to any part of the Derivative Works, in at least one
          of the following places: within a NOTICE text file distributed
          as part of the Derivative Works; within the Source form or
          documentation, if provided along with the Derivative Works; or,
          within a display generated by the Derivative Works, if and
          wherever such third-party notices normally appear. The contents
          of the NOTICE file are for informational purposes only and
          do not modify the License. You may add Your own attribution
          notices within Derivative Works that You distribute, alongside
          or as an addendum to the NOTICE text from the Work, provided
          that such additional attribution notices cannot be construed
          as modifying the License.

      You may add Your own copyright statement to Your modifications and
      may provide additional or different license terms and conditions
      for use, reproduction, or distribution of Your modifications, or
      for any such Derivative Works as a whole, provided Your use,
      reproduction, and distribution of the Work otherwise complies with
      the conditions stated in this License.

   5. Submission of Contributions. Unless You explicitly state otherwise,
      any Contribution intentionally submitted for inclusion in the Work
      by You to the Licensor shall be under the terms and conditions of
      this License, without any additional terms or conditions.
      Notwithstanding the above, nothing herein shall supersede or modify
      the terms of any separate license agreement you may have executed
      with Licensor regarding such Contributions.

   6. Trademarks. This License does not grant permission to use the trade
      names, trademarks, service marks, or product names of the Licensor,
      except as required for reasonable and customary use in describing the
      origin of the Work and reproducing the content of the NOTICE file.

   7. Disclaimer of Warranty. Unless required by applicable law or
      agreed to in writing, Licensor provides the Work (and each
      Contributor provides its Contributions) on an "AS IS" BASIS,
      WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or
      implied, including, without limitation, any warranties or conditions
      of TITLE, NON-INFRINGEMENT, MERCHANTABILITY, or FITNESS FOR A
      PARTICULAR PURPOSE. You are solely responsible for determining the
      appropriateness of using or redistributing the Work and assume any
      risks associated with Your exercise of permissions under this License.

   8. Limitation of Liability. In no event and under no legal theory,
      whether in tort (including negligence), contract, or otherwise,
      unless required by applicable law (such as deliberate and grossly
      negligent acts) or agreed to in writing, shall any Contributor be
      liable to You for damages, including any direct, indirect, special,
      incidental, or consequential damages of any character arising as a
      result of this License or out of the use or inability to use the
      Work (including but not limited to damages for loss of goodwill,
      work stoppage, computer failure or malfunction, or any and all
      other commercial damages or losses), even if such Contributor
      has been advised of the possibility of such damages.

   9. Accepting Warranty or Additional Liability. While redistributing
      the Work or Derivative Works thereof, You may choose to offer,
      and charge a fee for, acceptance of support, warranty, indemnity,
      or other liability obligations and/or rights consistent with this
      License. However, in accepting such obligations, You may act only
      on Your own behalf and on Your sole responsibility, not on behalf
      of any other Contributor, and only if You agree to indemnify,
      defend, and hold each Contributor harmless for any liability
      incurred by, or claims asserted against, such Contributor by reason
      of your accepting any such warranty or additional liability.

   END OF TERMS AND CONDITIONS

   APPENDIX: How to apply the Apache License to your work.

      To apply the Apache License to your work, attach the following
      boilerplate notice, with the fields enclosed by brackets "[]"
      replaced with your own identifying information. (Don't include
      the brackets!)  The text should be enclosed in the appropriate
      comment syntax for the file format. We also recommend that a
      file or class name and description of purpose be included on the
      same "printed page" as the copyright notice for easier
      identification within third-party archives.

   Copyright [yyyy] [name of copyright owner]

   Licensed under the Apache License, Version 2.0 (the "License");
   you may not use this file except in compliance with the License.
   You may obtain a copy of the License at

       http://www.apache.org/licenses/LICENSE-2.0

   Unless required by applicable law or agreed to in writing, software
   distributed under the License is distributed on an "AS IS" BASIS,
   WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
   See the License for the specific language governing permissions and
   limitations under the License.
```