# Manual test checklist (Windows) — v0.2.0-rc.1

For testing the release candidate on a real Windows PC. Automated Windows CI
already covers live typing into a standard EDIT and a RichEdit control,
follow-focus between two fields and password refusal
(`tests/e2e_windows.rs`); this list covers what CI cannot: real
applications, a real microphone, a browser, and your judgement of the text.

Tick each box, and write down anything odd (what you said, what was typed,
which app). **Never dictate real patient information while testing** — use
the sentences in §0.

## 0. Setup

- [ ] Unzip `sones-windows-x64` (CI artifact or release zip) into a folder,
      e.g. `C:\sones`. `sones.exe` sits next to the `models` folder.
- [ ] Run `sones.exe --version` in a terminal: it prints `0.2.0-rc.1`.
- [ ] Run `sones.exe --devices`: your microphone is listed.
- [ ] Start `sones.exe` (double-click). The small overlay appears at the
      top-left; Windows does not ask for network access.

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
as in the style guide (`HR`, `aspirin`, `BID`, `ECG`, `chest`), digits are
ASCII (`120`, not `۱۲۰`).

## 1. Notepad (standard EDIT control)

- [ ] Click into Notepad, press `Ctrl+Alt+Space`, read sentences 1–3 with a
      short pause between them, press `Ctrl+Alt+Space` again.
- [ ] Each sentence appeared **while you were still speaking**, one by one.
- [ ] Nothing was typed twice after Stop.
- [ ] Numbers and units correct: `120 روی 80 میلی‌متر جیوه`, `HR 96`, `aspirin 80 میلی‌گرم`.
- [ ] The Notepad window kept focus the whole time (the caret did not jump,
      the overlay never became the active window).
- [ ] Sentence 8: the filler «اِ» and the repeated «بیمار» are gone; «ندارد» is kept.

## 2. Microsoft Word (or WordPad)

- [ ] Same as §1 in a new Word document; Persian text shows right-to-left,
      English terms and numbers are not scrambled.
- [ ] Sentence 7 (mixed): `CBC و CRP درخواست شد.` in the right order.
- [ ] Word's autocorrect did not change the typed text (if it did, note
      what — that is Word, not sones, but worth knowing).
- [ ] If Word is not installed: WordPad (`write.exe`) uses the same RichEdit
      control as the CI test; check it instead.

## 3. Browser (manual only — not in CI)

A headless browser has no focused window for `SendInput`, so browser fields
are only tested here.

- [ ] Edge or Chrome: a plain `<textarea>` (e.g. any web form, or a new
      Gmail message body). Dictate sentences 1 and 4: text arrives, in order,
      once.
- [ ] A single-line `<input type="text">` (e.g. a search box): sentence 2
      arrives.
- [ ] A rich web editor (Google Docs or similar): text arrives; note
      whether the editor reformats it.
- [ ] Clicking the overlay's «شروع/توقف» button does not take focus away
      from the browser field.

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

## 5. Focus switching (follow_focus, the default)

- [ ] Start dictation in field A, say sentence 1, wait until it is typed.
- [ ] Click field B (same window), say sentence 2: it goes to **B**, and A
      keeps only sentence 1.
- [ ] Switch to another application's text field mid-dictation (Alt+Tab or
      click), say sentence 3: it goes to the newly focused field.
- [ ] Optional — `injection.target = "locked"` in
      `%APPDATA%\Sones\config.toml`, restart sones: after you click another
      field, later sentences are **not** typed anywhere; they go to
      «متن‌های بازیابی».

## 6. Password fields

- [ ] Focus a password field (Windows sign-in prompts excluded — use e.g. a
      website login form or a desktop app's password box) and dictate
      sentence 1. **Nothing is typed into the password field.**
- [ ] The overlay shows the sentence waiting; click a normal field and it is
      typed there — or press Stop first and find it under «متن‌های بازیابی».

## 7. Stop behaviour

- [ ] Stop in the middle of a sentence: the unfinished last sentence is
      typed once, at Stop, with a closing full stop.
- [ ] Press Stop twice quickly: nothing extra is typed.
- [ ] Press Start/Stop rapidly several times: no crash, no duplicated text.
- [ ] Close the target window during dictation, then Stop: the text is not
      typed elsewhere; it is under «متن‌های بازیابی».
- [ ] «متن‌های بازیابی»: the text can be copied and cleared; it is never
      typed automatically.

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
- [ ] Drag the overlay; restart sones: it reopens where you left it.
- [ ] `ui.high_contrast = true`: overlay readable.
- [ ] `processing.remove_fillers = false`: sentence 8 keeps «اِ» and the repeat.
- [ ] Unplug the microphone during dictation: a Persian error message, no
      crash; plug it back, Start works again.

## 10. Report back

For each failed box: the section number, the app, what you said, what was
typed (copy-paste), and the `profile` in use. Logs: run
`sones.exe` from a terminal with `[log] level = "debug"` to capture them
(logs are designed to hold no dictated text; check before sharing them).
