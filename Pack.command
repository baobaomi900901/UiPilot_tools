#!/bin/zsh
# Finder may have a smaller PATH than a user terminal.
set -u
if [[ -z "${SSL_CERT_FILE:-}" && -r /etc/ssl/cert.pem ]]; then
  export SSL_CERT_FILE=/etc/ssl/cert.pem
fi
cd -- "${0:A:h}" || exit 1
export PATH="$PATH:/opt/homebrew/bin:/usr/local/bin:$HOME/.local/bin"
if ! node -e 'process.exit(+process.versions.node.split(".")[0] >= 22 ? 0 : 1)' 2>/dev/null; then
  for candidate in "$HOME"/.nvm/versions/node/v22.*/bin(NOn); do
    if [[ -x "$candidate/node" ]]; then
      export PATH="$candidate:$PATH"
      break
    fi
  done
fi
if python3 -c 'import sys; sys.exit(sys.version_info < (3, 11))' 2>/dev/null; then
  python3 -X utf8 scripts/build-desktop.py "$@"
elif (( $+commands[uv] )); then
  uv run --no-project --python '>=3.11' scripts/build-desktop.py "$@"
else
  print -u2 '请先安装 Python 3.11 或更新版本，或安装 uv。'
  exit 1
fi
result=$?
if [[ -t 0 && $# -eq 0 ]]; then
  read -r '?按回车键关闭。'
fi
exit "$result"
