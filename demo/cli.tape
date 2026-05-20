# ntucool CLI demo tape.
# Regenerate with:  ./demo/record.sh   (needs vhs + ttyd + ffmpeg on PATH)
#
# `cool` here resolves to demo/bin/cool, a redacting wrapper around the real
# binary — the commands are real, the personal data on screen is not.

Output demo/cli.gif

Set Shell bash
Set FontSize 16
Set Width 1280
Set Height 860
Set Padding 24
Set Margin 20
Set MarginFill "#11111b"
Set BorderRadius 10
Set WindowBar Colorful
Set Theme "Catppuccin Mocha"
Set TypingSpeed 55ms

# --- hidden setup: redacting wrapper on PATH + a clean prompt ---
Hide
Type `export PATH="$DEMO_BIN:$PATH"`
Enter
Type `export PS1=$'\[\e[38;5;212m\]ntucool\[\e[0m\] \[\e[38;5;120m\]❯\[\e[0m\] '`
Enter
Type "clear"
Enter
Show

Sleep 800ms

Type "cool --help"
Sleep 500ms
Enter
Sleep 2.8s

Type "cool whoami"
Sleep 500ms
Enter
Sleep 2.2s

Type "cool course list"
Sleep 500ms
Enter
Sleep 3.2s

Type "cool grade"
Sleep 500ms
Enter
Sleep 3.8s

Type "cool submission mine --status graded"
Sleep 500ms
Enter
Sleep 4s

Sleep 1.2s
