#!/usr/bin/env bash
# Usage: smoke-web.sh [BASE_URL]   (default http://localhost:3000)
# Needs curl and jq. Each API call is retried up to 2 times when the request
# fails or answers success:false; retries are counted per site. get tries the
# first 3 list ids and reports any without an .m3u8 as nohls= (old YouPorn
# videos have none).
#
# With USER_AGENT set, the stream check fetches the first HLS playlist, its
# first variant and first segment with that agent and the site's Referer, as
# Backroom does. Stream links are bound to the IP that asked lustpress for
# them, so run this on the lustpress host.
set -u
BASE=${1:-http://localhost:3000}
SITES="xvideos xnxx pornhub redtube youporn"
EMPTY_NEWEST="xvideos xnxx"
SEARCH_KEY=amateur
MIN_FILLED_PCT=80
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

# Fails when fewer than MIN_FILLED_PCT of the items have a title, image and duration:
# a scraper that loses a field after a site redesign still finds the items.
fields_ok() {
  local field pct
  for field in title image duration; do
    pct=$(printf '%s' "$1" | jq --arg f "$field" \
      '(.data | length) as $n | if $n == 0 then 0 else ([.data[] | .[$f] | select(. != null and . != "")] | length) * 100 / $n | floor end')
    if [ "$pct" -lt "$MIN_FILLED_PCT" ]; then
      echo "$field on $pct% of items"
      return 1
    fi
  done
}

# Lists route ($@ = curl args) page 1 and 2: both non-empty, fields filled, different first items.
check_paged() {
  local label=$1 route=$2 p1 p2 why
  shift 2
  p1=$(call "$route" "$@" --data-urlencode page=1) || { echo "$label request failed"; return 1; }
  [ "$(count "$p1")" -ge 1 ] || { echo "$label is empty"; return 1; }
  why=$(fields_ok "$p1") || { echo "$label: $why"; return 1; }
  p2=$(call "$route" "$@" --data-urlencode page=2) || { echo "$label page 2 request failed"; return 1; }
  [ "$(count "$p2")" -ge 1 ] || { echo "$label page 2 is empty"; return 1; }
  [ "$(printf '%s' "$p1" | jq -r '.data[0].id')" != "$(printf '%s' "$p2" | jq -r '.data[0].id')" ] ||
    { echo "$label page 2 repeats page 1"; return 1; }
  printf '%s' "$(count "$p1")"
}

resolve() {
  case $2 in
    http*) printf '%s' "$2" ;;
    /*) printf '%s' "$(printf '%s' "$1" | grep -oE '^https?://[^/]+')$2" ;;
    *) printf '%s/%s' "$(dirname "${1%%\?*}")" "$2" ;;
  esac
}

first_uri() { grep -v '^#' | grep -m1 -v '^[[:space:]]*$' | tr -d '\r'; }

fetch_stream() {
  curl -sS -m 30 -A "$USER_AGENT" -e "https://www.$1.com/" "${@:2}"
}

# Master playlist → first variant → first segment, each answering 200.
check_stream() {
  local site=$1 url=$2 body uri depth code
  for depth in 1 2 3; do
    body=$(fetch_stream "$site" "$url" 2>/dev/null)
    [ "${body:0:7}" = "#EXTM3U" ] || { echo "playlist did not answer #EXTM3U: ${url%%\?*}"; return 1; }
    uri=$(printf '%s\n' "$body" | first_uri)
    [ -n "$uri" ] || { echo "playlist lists nothing: ${url%%\?*}"; return 1; }
    url=$(resolve "$url" "$uri")
    case ${uri%%\?*} in
      *.m3u8) continue ;;
    esac
    code=$(fetch_stream "$site" "$url" -r 0-65535 -o /dev/null -w '%{http_code}' 2>/dev/null)
    case $code in
      200 | 206) return 0 ;;
      *) echo "segment answered $code: ${url%%\?*}"; return 1 ;;
    esac
  done
  echo "playlists nest too deep"
  return 1
}

check_site() {
  local s=$1 r n uid='' get cat_id cand_ids='' more_ids='' id first_id='' first_get='' hls why
  local lists=""

  for r in front newest top; do
    out=$(call "$s/$r" --data-urlencode page=1) || { echo "$r request failed"; return 1; }
    if [ "$(count "$out")" -lt 1 ] && [ "$r" = newest ] && [[ " $EMPTY_NEWEST " == *" $s "* ]]; then
      lists="$lists $r=0(documented-empty)"
      continue
    fi
    n=$(check_paged "$r" "$s/$r") || { echo "$n"; return 1; }
    lists="$lists $r=$n"
    if [ -z "$cand_ids" ]; then
      cand_ids=$(printf '%s' "$out" | jq -r '.data[0:3][].id' | tr '\n' ' ')
      more_ids=$(printf '%s' "$out" | jq -r '.data[3:10][].id' | tr '\n' ' ')
    fi
  done

  n=$(check_paged search "$s/search" --data-urlencode "key=$SEARCH_KEY") || { echo "$n"; return 1; }
  lists="$lists search=$n"

  out=$(call "$s/categories") || { echo "categories request failed"; return 1; }
  n=$(count "$out")
  [ "$n" -ge 1 ] || { echo "categories is empty"; return 1; }
  cat_id=$(printf '%s' "$out" | jq -r '.data[0].id')
  lists="$lists categories=$n"

  n=$(check_paged "category $cat_id" "$s/category" --data-urlencode "id=$cat_id") || { echo "$n"; return 1; }
  lists="$lists category=$n"

  out=$(call "$s/category" --data-urlencode "id=$cat_id" --data-urlencode page=9999) || { echo "category $cat_id page 9999 failed"; return 1; }
  printf '%s' "$out" | jq -e '.data == []' >/dev/null || { echo "category $cat_id page 9999 is not empty"; return 1; }

  for id in $cand_ids; do
    get=$(call "$s/get" --data-urlencode "id=$id") || { echo "get $id failed"; return 1; }
    printf '%s' "$get" | jq -e '.data.title != null and .data.title != ""' >/dev/null || { echo "get $id has no title"; return 1; }
    printf '%s' "$get" | jq -e '(.data.tags // []) | length >= 1' >/dev/null || { echo "get $id has no tags"; return 1; }
    if printf '%s' "$get" | jq -e '[.data | .. | scalars | select(. == "None")] | length > 0' >/dev/null; then
      echo "get $id contains \"None\""; return 1
    fi
    [ -z "$uid" ] && uid=$(printf '%s' "$get" | jq -r '.data.uploader.id // empty')
    if printf '%s' "$get" | jq -e '[.assets[]? | select(test("\\.m3u8"))] | length >= 1' >/dev/null; then
      [ -z "$first_id" ] && { first_id=$id; first_get=$get; }
    else
      lists="$lists nohls=$id"
    fi
  done
  [ -n "$first_id" ] || { echo "no .m3u8 asset for any of: $cand_ids"; return 1; }
  # Pornhub leaves the uploader off many videos, so look further down the list for one.
  for id in $more_ids; do
    [ -n "$uid" ] && break
    get=$(call "$s/get" --data-urlencode "id=$id") || continue
    uid=$(printf '%s' "$get" | jq -r '.data.uploader.id // empty')
  done
  [ -n "$uid" ] || { echo "no uploader on any of: $cand_ids$more_ids"; return 1; }

  out=$(call "$s/related" --data-urlencode "id=$first_id") || { echo "related $first_id failed"; return 1; }
  [ "$(count "$out")" -ge 1 ] || { echo "related is empty"; return 1; }

  out=$(call "$s/uploader" --data-urlencode "id=$uid" --data-urlencode page=1) || { echo "uploader $uid request failed"; return 1; }
  [ "$(count "$out")" -ge 1 ] || { echo "uploader $uid is empty"; return 1; }
  why=$(fields_ok "$out") || { echo "uploader $uid: $why"; return 1; }
  lists="$lists uploader=$(count "$out")"

  if [ -n "${USER_AGENT:-}" ]; then
    hls=$(printf '%s' "$first_get" | jq -r '[.assets[] | select(test("\\.m3u8"))][0]')
    why=$(check_stream "$s" "$hls") || { echo "stream $first_id: $why"; return 1; }
    lists="$lists stream=ok"
  else
    lists="$lists stream=skipped(no USER_AGENT)"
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
