# Manual test checklist (Windows) — v0.3.4

For testing the release candidate on a real Windows PC. Automated Windows CI
already covers live typing into a standard EDIT and a RichEdit control,
follow-focus between two fields after a real mouse click, password refusal,
a sentence interrupted by a click into another window (held in recovery),
a focus change without user input (not followed) (`tests/e2e_windows.rs`),
and a WinForms form in another process reached through UI Automation, with
its password box refused (`tests/injection_windows.rs`). This list covers
what CI cannot: real applications (Chrome, Edge, Word, Notepad, EMR), a real
microphone, and your judgement of the text.

**How targets work since Step 2 (window binding).** Each sentence is bound
to the window and field that had focus when you *started* saying it. If you
switch windows or fields while saying a sentence, that sentence is **not**
typed into the new place: it is held under untyped text («کپی متن تایپ‌نشده» in the menu) and the overlay
says the target changed. The *next* sentence goes to the field you clicked
(or reached with Alt+Tab / a key). A window that grabs focus on its own (a
pop-up, a notification) never receives text. Password fields, terminals,
password managers, remote-desktop/Citrix viewers and windows running as
administrator are always refused (`[injection] deny_apps`, see
`config.example.toml`).

**Streaming, caret bubble and bilingual terms (rc.3/rc.4).** The default
is now `injection.mode = "live"` (each sentence typed once, when final). With
`injection.mode = "streaming"` (opt-in) words appear while you speak, already
processed: a term appears as its English term («آسپرین» → `aspirin`; with
`term_style = "bilingual"`, «آسپرین (aspirin)») once the next word is known; numbers, doses and negations appear only once the
sentence is final. If the recognizer changes a word it already typed, Sones
erases just that tail of *its own* text and types the final sentence
(`stream_correction = "replace"`), unless you typed or clicked meanwhile —
then it types nothing more (never both versions), keeps the final sentence
as untyped text and shows a review notice. If you switch windows
mid-sentence, typing stops and the rest of that sentence goes to
untyped text («کپی متن تایپ‌نشده» in the menu). A small bubble next to the cursor shows the words still
being recognized and any error message; it only displays text.

**The round button (rc.4).** The overlay is one round button: left click =
start/stop, drag = move, right click = menu (untyped text when there is any, microphone,
high contrast, settings file, quit). Purple-to-blue = ready, red with a
level ring = listening, deep indigo dots = working, orange with a number =
error or untyped text waiting.

Tick each box, and write down anything odd (what you said, what was typed,
which app). **Never dictate real patient information while testing** — use
the sentences in §0.

## 0. Setup

- [ ] Unzip `sones-windows-x64` (CI artifact or release zip) into a folder,
      e.g. `C:\sones`. `sones.exe` sits next to the `models` folder.
- [ ] Run `sones-cli.exe --version` in a terminal: it prints `0.3.4`.
- [ ] Run `sones-cli.exe --devices`: your microphone is listed.
- [ ] Start `sones.exe` (double-click): **no console (CMD) window opens**,
      and `%LOCALAPPDATA%\Sones\logs\sones.log` is created. A round microphone button appears
      at the top-left; Windows does not ask for network access.

Test sentences (invented; read them naturally, numbers as words):

1. «فشار خون بیمار صد و بیست روی هشتاد میلی‌متر جیوه است.»
2. «ضربان قلب نود و شش بار در دقیقه و منظم است.»
3. «آسپرین هشتاد میلی‌گرم روزانه ادامه یابد.»
4. «بیمار تب ندارد و درد قفسه سینه را انکار می‌کند.»
5. «متفورمین پانصد میلی‌گرم دو بار در روز تجویز شد.»
6. «در نوار قلب تغییرات ایسکمیک دیده نشد.»
7. Mixed: «CBC و CRP درخواست شد.»
8. With hesitation: «اِ بیمار بیمار تب ندارد.»

For every typed sentence check: **numbers are exactly what you said**,
**negations are kept** («ندارد», «نشد», «انکار»), English terms are written
as in the style guide (`HR`, `aspirin`, `q12h` for «دو بار در روز» since
v0.3.1, `ECG`, `chest`), digits are
ASCII (`120`, not `۱۲۰`).

## 1. Notepad (Windows 10: EDIT control; Windows 11: new Notepad)

- [ ] Click into Notepad, press `Ctrl+Alt+Space`, read sentences 1–3 with a
      short pause between them, press `Ctrl+Alt+Space` again.
- [ ] Each sentence appeared **while you were still speaking**, one by one.
- [ ] Nothing was typed twice after Stop.
- [ ] Numbers and units correct: `120 روی 80 میلی‌متر جیوه`, `HR 96`, `aspirin 80 میلی‌گرم`.
- [ ] The Notepad window kept focus the whole time (the caret did not jump,
      the overlay never became the active window).
- [ ] Sentence 8: the filler «اِ» and the repeated «بیمار» are gone; «ندارد» is kept.
- [ ] Streaming: words appear before you finish the sentence; no character
      is ever deleted by sones (watch the end of the line while speaking).
- [ ] Terms (default `term_style = "replace"`): sentence 3 reads
      `aspirin 80 میلی‌گرم …` — no Persian word in parentheses, the dose is
      written once, digits ASCII. With `term_style = "bilingual"` in
      `%APPDATA%\Sones\config.toml` it reads `آسپرین (aspirin) 80 میلی‌گرم …`.
- [ ] Caret bubble: the not-yet-final words show in a small bubble next to
      the text cursor; clicking through it reaches Notepad; the bubble
      never types anything and never takes focus.
- [ ] Switch to another window in the middle of a sentence (click it): the
      rest of that sentence is **not** typed there; it is under
      untyped text («کپی متن تایپ‌نشده» in the menu); the next sentence goes to the window you clicked.
- [ ] Windows 11 only: the new Notepad (tabs) receives the text too (its
      editor is `RichEditD2DPT`); note your Windows version and build.
- [ ] Windows 11 only: no character is repeated or replaced. Say «یک دو
      سه، امتحان می‌کنم، می‌تونی خوب بنویسی یا نه؟»: the words arrive as
      spoken, not «کککک», «مممممم», «؟؟؟؟» (fixed by
      `injection.paced_classes`, 2026-12-22). If it still happens, raise
      `paced_delay_ms` (e.g. 30) and note which value fixes it; with
      `paced_delay_ms = 0` the old behavior returns, for comparison.

## 2. Microsoft Word (or WordPad)

- [ ] Same as §1 in a new Word document; Persian text shows right-to-left,
      English terms and numbers are not scrambled.
- [ ] Sentence 7 (mixed): `CBC و CRP درخواست شد.` in the right order.
- [ ] Word's autocorrect did not change the typed text (if it did, note
      what — that is Word, not sones, but worth knowing).
- [ ] If Word is not installed: WordPad (`write.exe`) uses the same RichEdit
      control as the CI test; check it instead.
- [ ] Word is reached through UI Automation (its document is not a classic
      edit control). If nothing is typed and the sentence lands in
      untyped text («کپی متن تایپ‌نشده» in the menu), note the Word version (File → Account) and the
      overlay message — that is the case to report.
- [ ] Click into a Word **read-only** document (Protected View, or
      Review → Restrict Editing): nothing is typed.

## 3. Browsers: Chrome and Edge (manual only — not in CI)

A headless browser has no focused window for `SendInput`, so browser fields
are only tested here. Browser fields are reached through UI Automation; do
every box in **Chrome and in Edge** (and Firefox if you use it).

- [ ] A plain `<textarea>` (e.g. any web form, or a new Gmail message
      body). Dictate sentences 1 and 4: text arrives, in order, once.
- [ ] The **first** dictation right after opening the browser: text still
      arrives (the browser builds its accessibility tree on first contact;
      if the first sentence lands in untyped text («کپی متن تایپ‌نشده» in the menu) instead, report it).
- [ ] A single-line `<input type="text">` (e.g. a search box): sentence 2
      arrives.
- [ ] Two fields on the **same page**: dictate sentence 1 into field 1,
      click field 2, dictate sentence 2: it goes to field 2 only.
- [ ] Click on plain page text (not a field) and dictate: nothing is typed
      (no keyboard shortcuts fire on the page); the sentence waits.
- [ ] A rich web editor (Google Docs or similar): text arrives; note
      whether the editor reformats it.
- [ ] Clicking the round button (start/stop) does not take focus away from
      the browser field; the caret stays where it was.

## 4. EMR-like forms (several fields)

Use a real EMR test/training environment if you have one (never a live
patient chart), or any form with several text fields (a desktop app's
settings dialog, a web form).

- [ ] Dictation into each field type works: single-line, multi-line.
- [ ] A **read-only** field: nothing is typed; the sentence waits in the
      overlay («… جمله منتظر یک فیلد متنی است»).
- [ ] A **disabled** field or a button/checkbox focused: same, nothing typed.
- [ ] After that, click a normal text field: the waiting sentence is typed
      there, once.
- [ ] Note the EMR's technology if you know it (WinForms, WPF, web/Electron,
      Citrix/remote desktop). Citrix and remote-desktop viewers are denied by
      default: the sentence goes to recovery. That is intended (the remote
      field cannot be checked); report it if your clinic needs it.
- [ ] An EMR running **as administrator** (elevated): nothing is typed, the
      sentence is held (Windows would silently drop the keys otherwise).

## 5. Switching windows and fields (follow_focus, the default)

- [ ] Start dictation in field A, say sentence 1, wait until it is typed.
- [ ] *Between* sentences, click field B (same window), say sentence 2: it
      goes to **B**, and A keeps only sentence 1.
- [ ] *Between* sentences, switch to another application's text field
      (click it, or Alt+Tab), say sentence 3: it goes to the newly focused
      field.
- [ ] **Mid-sentence switch:** start saying sentence 4 in Notepad and,
      while still speaking, click into a Chrome text field; finish the
      sentence. Sentence 4 is typed **nowhere** (neither Chrome nor
      Notepad); the overlay reports the target changed and the sentence is
      under untyped text («کپی متن تایپ‌نشده» in the menu). Say sentence 5: it goes to Chrome.
- [ ] Same mid-sentence switch from Word to Edge, and from a browser field
      to another field on the same page.
- [ ] A window that takes focus by itself (e.g. a reminder or chat pop-up
      appearing while you dictate): the next sentence is **not** typed into
      it; it is held in recovery.
- [ ] Alt+Tab to a terminal (cmd / PowerShell / Windows Terminal) and
      dictate: nothing is typed; the sentence is held.
- [ ] Optional — `injection.target = "locked"` in
      `%APPDATA%\Sones\config.toml`, restart sones: after you click another
      field, later sentences are **not** typed anywhere; they go to
      untyped text («کپی متن تایپ‌نشده» in the menu).

## 6. Password fields

- [ ] Focus a password field (Windows sign-in prompts excluded — use e.g. a
      website login form or a desktop app's password box) and dictate
      sentence 1. **Nothing is typed into the password field.**
- [ ] Repeat in **Chrome**, **Edge** (`<input type="password">`, e.g. any
      site's sign-in page) and in a desktop app's password box (e.g. a
      WinForms/WPF login dialog of your EMR test environment).
- [ ] Mid-sentence: start a sentence in a normal field, click the password
      field while still speaking, finish: nothing in either field; the
      sentence is in untyped text («کپی متن تایپ‌نشده» in the menu).
- [ ] The overlay shows the sentence waiting; click a normal field and it is
      typed there — or press Stop first and find it under untyped text («کپی متن تایپ‌نشده» in the menu).

## 7. Stop behaviour

- [ ] Stop in the middle of a sentence: the unfinished last sentence is
      typed once, at Stop, with a closing full stop.
- [ ] Press Stop twice quickly: nothing extra is typed.
- [ ] Press Start/Stop rapidly several times: no crash, no duplicated text.
- [ ] Close the target window during dictation, then Stop: the text is not
      typed elsewhere; it is under untyped text («کپی متن تایپ‌نشده» in the menu).
- [ ] Untyped text: the menu shows «کپی متن تایپ‌نشده (n)»; it copies
      (the bubble says «… کپی شد»), Ctrl+V pastes it; «پاک کردن متن
      تایپ‌نشده…» needs a second, confirming choice; it is never typed
      automatically.
- [ ] Start dictation with the cursor on the desktop (no text field) and
      say a sentence: after about 3 s the bubble says the text was not
      typed and was kept; dictation does not look stuck; click into
      Notepad and say the next sentence: it is typed there.

## 8. Profiles and speed (`[asr] profile`)

Edit `%APPDATA%\Sones\config.toml` (create it from `config.example.toml`),
restart sones after each change, dictate sentences 1–6.

- [ ] `profile = "balanced"` (default): note how quickly sentences appear
      and how accurate they are.
- [ ] `profile = "quality"`: more accurate? slower to appear? CPU use?
- [ ] `profile = "low_end"`: still usable on this PC? accuracy drop?
- [ ] Note your CPU model and RAM next to the results.

## 9. Other settings

- [ ] `ui.hotkey = "Ctrl+Shift+F9"`: the new hotkey works, the old one does not.
- [ ] Drag the round button; restart sones: it reopens where you left it.
      Drag it partly off screen: it stays fully visible.
- [ ] A short click on the button toggles; a drag never toggles.
- [ ] Right-click menu: every entry is Persian and readable; the
      microphone list shows your devices with the current one checked;
      after choosing an entry the cursor is back in your field.
- [ ] With untyped text: «نمایش متن تایپ‌نشده» shows it in the bubble;
      «کپی متن تایپ‌نشده» copies. Without any: these entries are absent.
- [ ] High contrast (menu or `ui.high_contrast = true`): button readable.
- [ ] Display scaling 100 % / 125 % / 150 % / 200 %: the button edge is
      smooth (no jagged steps, no blur), the microphone is centered, nothing
      is cut off. The bubble next to the cursor scales with the text.
- [ ] Two monitors with different scaling: drag the button from one to the
      other; it resizes on arrival and stays sharp; the drag never toggles.
- [ ] Hover: the button brightens slightly; moving away restores it. Press
      and hold: it darkens; release over it: it toggles. Your field keeps
      the cursor in every case.
- [ ] Click just outside the circle (in the square's corner): the window
      underneath gets the click; dictation does not toggle.
- [ ] Idle for a minute (Task Manager): Sones' CPU stays near 0 %.
- [ ] Streaming correction: say a sentence slowly, watch a word change at
      the end; the field ends with the final sentence and nothing before
      that sentence was touched. Repeat while typing a letter into the field
      mid-sentence: nothing is erased (the final words are appended).
- [ ] Narrator (Win+Ctrl+Enter): moving to the button reads «Sones – دکمهٔ
      دیکته» and its state.
- [ ] `processing.remove_fillers = false`: sentence 8 keeps «اِ» and the repeat.
- [ ] Unplug the microphone during dictation: a Persian error message, no
      crash; plug it back, Start works again.

## 10. Medical dictionary and decoder biasing (v0.3.0)

New in v0.3.0: the recognizer is biased toward the clinical terms of the
owner's dictionary and nursing templates (`[asr.biasing]`, on by default),
and the text layer writes them as the style guide does. Use the `balanced`
profile unless a box says otherwise. Invented sentences only.

Letter spellings from the templates (say the letters as in the template):

- [ ] «آزمایشات سی بی سی و پی تی و پی تی تی ارسال شد» → `CBC`, `PT`, `PTT`
      typed alone (not «سی بی سی (CBC)»). Note if «سی بی سی» comes out as
      «30 بی 30» (known miss).
- [ ] «پی آر هشتاد و هشت و اس پی او تو نود و شش» → `PR 88`, `SpO2 96`;
      the numbers are exactly what you said.
- [ ] «آی وی لاین سایز بیست دارد» → `IV-Line`, `20` unchanged.
- [ ] «بیمار او او بی با کمک است» → `OOB`.

Persian nursing words (typed in Persian, spelled correctly):

- [ ] «فلبیت و قرمزی ندارد» → «فلبیت», and «ندارد» kept.
- [ ] «دیورز مثبت است» → «دیورز».
- [ ] «مددجو آگاه به زمان و مکان است» → «مددجو».

Safety:

- [ ] Numbers and negations are unchanged in every sentence above and in
      §0 sentences 1–5 (compare with what you said, word by word).
- [ ] 30 s of silence while listening: nothing is typed.
- [ ] 30 s of room noise (fan, keyboard, a conversation in the background,
      a radio): no clinical terms (CBC, PR, SpO2, IV-Line …) appear.
- [ ] `[asr.biasing] enabled = false`, restart: the same sentences still
      work, letter spellings may be recognized worse; nothing else changes.

Speed:

- [ ] `profile = "low_end"` (beam 2): dictate the sentences above while
      watching Task Manager; note the CPU % of `sones.exe` and whether
      sentences appear noticeably later than with `balanced`.

## 10b. v0.3.1 fixes and owner decisions

Invented sentences only; compare with what you said, word by word.

- [ ] «گازهای خون شریانی پی او تو شصت» → «ABG پی او تو 60» (never `SpO2`);
      «اس پی او تو نود و شش» → `SpO2 96`.
- [ ] «هپارین پنج هزار واحد زیر پوستی» → `heparin` … `SC`;
      «آمفیزم زیر پوستی ندارد» and «خونریزی زیر پوستی ندارد» stay Persian.
- [ ] «متفورمین پانصد میلی‌گرم دو بار در روز» → `q12h`; «دارو روزی یک بار» → `daily`;
      typed `qd` → `daily`; «بی آی دی» → `BID`.
- [ ] «شربت پنج سی سی» → «mL» after the number, the number unchanged;
      «سی سی یو» → `CCU`.
- [ ] «بیمار ناشتا است», «پس از عمل»: typed in Persian, unchanged.
- [ ] «پتاسیم بیست میلی گرم»: the unit is never typed as «میلی اکی والان».
- [ ] «فلویید ندارد» (fluid) is never typed «فلبیت ندارد».

## 11. Report back

For each failed box: the section number, the app, what you said, what was
typed (copy-paste), and the `profile` in use. Logs: run
`sones-cli.exe` (no arguments) from a terminal with `[log] level = "debug"`
to see them live, or send `%LOCALAPPDATA%\Sones\logs\sones.log` from a
`sones.exe` run
(logs are designed to hold no dictated text; check before sharing them).
