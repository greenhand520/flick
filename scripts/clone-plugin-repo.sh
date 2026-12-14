#!/usr/bin/env bash
# 把 flick_plugin 仓库放到宿主仓库根目录下。
#
# 宿主对插件契约层的依赖全部是相对路径（`flick_plugin/crates/*`）。宿主的
# `Cargo.toml` 里 `exclude = ["flick_plugin"]`，所以它只被当作路径依赖使用，
# 不会被并进宿主的 workspace。
#
# 用法（在宿主仓库根目录执行）：
#     ./scripts/clone-plugin-repo.sh
# 已有目录时更新到最新：
#     ./scripts/clone-plugin-repo.sh --update
set -euo pipefail

REPO_URL="${FLICK_PLUGIN_REPO:-https://github.com/greenhand520/flick_plugin.git}"
DEST="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)/flick_plugin"

if [[ "${1:-}" == "--update" ]]; then
    if [[ ! -d "$DEST/.git" ]]; then
        echo "flick_plugin 还没有克隆，先不带 --update 跑一次" >&2
        exit 1
    fi
    git -C "$DEST" pull --ff-only
    exit 0
fi

if [[ -d "$DEST/.git" ]]; then
    echo "flick_plugin 已存在：$DEST"
    echo "想更新到最新请加 --update"
    exit 0
fi

if [[ -e "$DEST" ]]; then
    echo "$DEST 已存在但不是 git 仓库，请先手动处理" >&2
    exit 1
fi

git clone "$REPO_URL" "$DEST"
echo
echo "已克隆到 $DEST"
echo "之后宿主与插件仓库可以一起构建：cargo check"
