#!/usr/bin/env bash
# await.sh <附件> <任务名的开头> <放哪>：等同一次运行里的那个任务把 <附件> 传上来，下载、解开。不用
# needs 接着：那样要等它整个做完、这边才开始开机，白等一分钟。它没成、没传就完了的，这里报错。附件在别的运行里的
# 设 RUN。要 GH_TOKEN、actions: read。
set -euo pipefail
repo="repos/$GITHUB_REPOSITORY/actions"
api="$repo/runs/${RUN:-$GITHUB_RUN_ID}"

# 不用 download-artifact：刚传好的那几秒，它说没有这个附件，整个任务就挂了
fetch() {
  local zip id
  zip=$(mktemp); mkdir -p "$2"
  for _ in 1 2 3 4 5 6; do
    id=$(gh api "$api/artifacts?name=$1" --jq '.artifacts[0].id // empty') &&
      gh api "$repo/artifacts/$id/zip" > "$zip" && unzip -oq "$zip" -d "$2" && rm "$zip" && return
    sleep 5
  done
  echo "$1 传好了，下载不下来"
  return 1
}

seen=none
for try in $(seq 1 480); do
  # 和上次一样的只回 304，不算进接口的额度（整个仓库一小时共 1000 次，十几台机器一起问很快用光）
  list=$(gh api -i -H "If-None-Match: $seen" "$api/artifacts?per_page=100" 2>/dev/null | tr -d '\r' || true)
  if grep -qE "\"name\": ?\"$1\"" <<<"$list"; then
    fetch "$1" "$3"
    exit
  fi
  tag=$(sed -n 's/^etag: //Ip' <<<"$list" | head -n 1)
  seen=${tag:-$seen}
  # 它挂了没有，一分钟看一次
  if [ $((try % 12)) = 0 ]; then
    state=$(gh api "$api/attempts/$GITHUB_RUN_ATTEMPT/jobs?per_page=100" --jq ".jobs[] | select(.name | startswith(\"$2\")) | \"\(.status) \(.conclusion // \"\")\"" 2>/dev/null || true)
    case "$state" in
      "completed success") ;; # 刚传完，列表里马上就有
      completed*) echo "$2：$state，没有 $1"; exit 1 ;;
    esac
  fi
  sleep 5
done
echo "等了 40 分钟，$2 还没传 $1"
exit 1
