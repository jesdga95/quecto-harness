#!/bin/sh
# Builds the repository the golden was read from. Usage: repo.sh FOLDER
set -e
mkdir -p "$1/up" "$1/top" && cd "$1/top"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 LC_ALL=C
export GIT_AUTHOR_NAME=Test GIT_AUTHOR_EMAIL=t@e.x GIT_COMMITTER_NAME=Test GIT_COMMITTER_EMAIL=t@e.x
at() { export GIT_AUTHOR_DATE="$1 +0000" GIT_COMMITTER_DATE="$1 +0000"; }
git init -q --bare -b main ../up/repo.git
git init -q -b main
git config user.name Test
git config user.email t@e.x
mkdir app app/sub
seq 1 40 > app/a.txt
printf 'one\r\ntwo\r\nthree\r\n' > app/crlf.txt
printf 'caf\351 one\nx\n' > app/latin.txt
printf 'func top() {\n1\n2\n3\n4\n5\n\t6\n7\n}\n' > app/code.go
printf 'a\0b' > app/bin.dat
echo gone > app/gone.txt
echo out > outside.txt
printf 'no newline' > app/end.txt
git add .
at 1700000000; git commit -q -m 'First' -m 'With a body.

Two paragraphs.  '
git remote add origin ../up/repo.git
git push -q -u origin main
seq 1 700 > app/sub/long.txt
rm app/gone.txt
git add -A
at 1700000100; git commit -q -m 'Second <&> "quoted"'
git branch side HEAD~1
sed -e 's/^3$/THREE/' -e 's/^38$/&\nmore/' app/a.txt > t && mv t app/a.txt
printf 'one\r\n2\r\nthree\r\n' > app/crlf.txt
printf 'caf\351 \377\376 two\nx\n' > app/latin.txt
sed 's/6/six/' app/code.go > t && mv t app/code.go
printf 'a\0c' > app/bin.dat
printf 'no newline still' > app/end.txt
seq 1 1400 | sed 's/$/ x/' > app/sub/long.txt
echo changed > outside.txt
git add app/a.txt app/code.go
echo last >> app/a.txt
rm app/crlf.txt
echo new > app/staged.txt; git add app/staged.txt
echo tail >> app/staged.txt
printf 'u1\r\nu2\n\nu4' > app/untracked.txt
seq 1 650 > app/untracked_long.txt
printf 'x\0' > app/untracked.bin
: > app/empty.txt
ln -s ../outside.txt app/link
printf 'q\n' > 'app/quo"te	tab.txt'
printf 'sp\n' > 'app/with space é.txt'
echo r > root.txt
