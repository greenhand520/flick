#!/usr/bin/env bash
# 初始化插件注册 crate 的生成文件。
#
# 仓库只提交 `Cargo.toml.template` / `src/lib.rs.template`，真实文件由本脚本生成，
# 因此全新检出必须先执行本脚本，否则 `cargo` 无法加载 workspace。
# 脚本刻意不依赖 cargo（鸡生蛋：没有 Cargo.toml 时 cargo 本身跑不起来）。
#
# 用法：
#   ./scripts/bootstrap-plugins.sh           # 已存在则跳过
#   ./scripts/bootstrap-plugins.sh --force   # 强制覆盖（会丢弃 sync 生成的依赖）
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
register_dir="$root_dir/plugin-bridges/flick-plugin-register"
force=0
if [[ "${1:-}" == "--force" ]]; then
  force=1
fi

copy_template() {
  local source_path="$1"
  local target_path="$2"
  if [[ -f "$target_path" && "$force" -eq 0 ]]; then
    echo "skip existing: ${target_path#"$root_dir"/}"
    return
  fi
  cp "$source_path" "$target_path"
  echo "created: ${target_path#"$root_dir"/}"
}

copy_template "$register_dir/Cargo.toml.template" "$register_dir/Cargo.toml"
copy_template "$register_dir/src/lib.rs.template" "$register_dir/src/lib.rs"

echo "bootstrap done. next: cargo xtask plugins sync"
