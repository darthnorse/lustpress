#!/usr/bin/env bash
# Usage: smoke-web.sh [BASE_URL]   (default http://192.168.1.52:3000)
# Needs curl and jq. Each call is retried up to 2 times when the request fails
# or answers success:false; retries are counted per site. get tries the first
# 3 list ids and reports any without an .m3u8 as nohls= (old YouPorn videos
# have none).
set -u
BASE=${1:-http://192.168.1.52:3000}
SITES="xvideos xnxx pornhub redtube youporn"
EMPTY_NEWEST="xvideos xnxx"
RETRIES_FILE=$(mktemp)
trap 'rm -f "$RETRIES_FILE"' EXIT

call() {
  local route=$1 out i
  shift
  for i in 0 1 2; do
    out=$(curl -sS -m 40 -G "$BASE/$route" "$@" 2>/dev/null)
    if [ -n "$out" ] && [ "$(printf '%s' "$out" | jq -r '.success // false' 2>/dev/null)" = true ]; then
      printf '%s' "$out"
      return 0
    fi
    [ "$i" -lt 2 ] && echo x >>"$RETRIES_FILE"
  done
  return 1
}

count() { printf '%s' "$1" | jq '.data | length'; }

check_site() {
  local s=$1 r n first_id uid get cat_id cand_ids='' id
  local lists=""

  for r in front newest top; do
    out=$(call "$s/$r" --data-urlencode page=1) || { echo "$r request failed"; return 1; }
    n=$(count "$out")
    if [ "$n" -lt 1 ]; then
      if [ "$r" = newest ] && [[ " $EMPTY_NEWEST " == *" $s "* ]]; then
        lists="$lists $r=0(documented-empty)"
        continue
      fi
      echo "$r is empty"; return 1
    fi
    lists="$lists $r=$n"
    [ -z "${cand_ids:-}" ] && cand_ids=$(printf '%s' "$out" | jq -r '.data[0:3][].id')
  done

  out=$(call "$s/categories") || { echo "categories request failed"; return 1; }
  n=$(count "$out")
  [ "$n" -ge 1 ] || { echo "categories is empty"; return 1; }
  cat_id=$(printf '%s' "$out" | jq -r '.data[0].id')
  lists="$lists categories=$n"

  out=$(call "$s/category" --data-urlencode "id=$cat_id" --data-urlencode page=1) || { echo "category $cat_id request failed"; return 1; }
  n=$(count "$out")
  [ "$n" -ge 1 ] || { echo "category $cat_id is empty"; return 1; }
  lists="$lists category=$n"

  out=$(call "$s/category" --data-urlencode "id=$cat_id" --data-urlencode page=9999) || { echo "category $cat_id page 9999 failed"; return 1; }
  printf '%s' "$out" | jq -e '.data == []' >/dev/null || { echo "category $cat_id page 9999 is not empty"; return 1; }

  first_id=''
  for id in $cand_ids; do
    get=$(call "$s/get" --data-urlencode "id=$id") || { echo "get $id failed"; return 1; }
    if printf '%s' "$get" | jq -e '[.assets[]? | select(test("\\.m3u8"))] | length >= 1' >/dev/null; then
      first_id=$id
      break
    fi
    lists="$lists nohls=$id"
  done
  [ -n "$first_id" ] || { echo "no .m3u8 asset for any of: $cand_ids"; return 1; }
  if printf '%s' "$get" | jq -e '[.data | .. | scalars | select(. == "None")] | length > 0' >/dev/null; then
    echo "get $first_id contains \"None\""; return 1
  fi
  out=$(call "$s/related" --data-urlencode "id=$first_id") || { echo "related $first_id failed"; return 1; }
  [ "$(count "$out")" -ge 1 ] || { echo "related is empty"; return 1; }

  uid=$(printf '%s' "$get" | jq -r '.data.uploader.id // empty')
  if [ -n "$uid" ]; then
    out=$(call "$s/uploader" --data-urlencode "id=$uid" --data-urlencode page=1) || { echo "uploader $uid request failed"; return 1; }
    [ "$(count "$out")" -ge 1 ] || { echo "uploader $uid is empty"; return 1; }
    lists="$lists uploader=$(count "$out")"
  else
    lists="$lists uploader=n/a"
  fi
  echo "ok$lists"
}

fail=0
for s in $SITES; do
  : >"$RETRIES_FILE"
  msg=$(check_site "$s")
  rc=$?
  retries=$(wc -l <"$RETRIES_FILE" | tr -d ' ')
  if [ $rc -eq 0 ]; then
    printf '%-9s PASS retries=%s %s\n' "$s" "$retries" "${msg#ok }"
  else
    printf '%-9s FAIL retries=%s %s\n' "$s" "$retries" "$msg"
    fail=1
  fi
done
exit $fail
