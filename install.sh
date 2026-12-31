#!/bin/bash
set -euo pipefail

rid=z2K8fticzSEZb5PF9YDFk2GHY3V3b
delegate=z6MkkqggdCL9gzKmDcrEYVjT4NW5TbB8E6jmkrnW34sj9oih
https_seed=oak.radicle.garden
stable_base=868b0c824a88fde6517187d9b02a0397a2e3ffbc
unstable_base=2a07e65b9b353443aaac35218408efe26a742a7d
box=pengvin
box_image=docker.io/library/archlinux:latest
box_mark=/etc/wingvin-installer-box
box_packages=(base-devel git python python-numpy rustup glslang ninja cmake unzip 7zip vulkan-headers vulkan-icd-loader
  libxcb libx11 libxshmfence libxrandr wayland libpipewire libxcursor libxi libxss libxkbcommon-x11 fontconfig
  alsa-lib libpulse mesa)
export GIT_TERMINAL_PROMPT=0 GIT_NO_REPLACE_OBJECTS=1
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE

stop() {
  printf '%s\n' "$1" >&2
  exit "${2:-12}"
}

step() {
  printf '\n==> %s\n' "$1"
}

progress() {
  [[ $mode != --update || -z $report ]] || printf '::pengvin::%s\n' "$*"
}

contained() {
  [[ -e /run/.containerenv || -e /.dockerenv ]]
}

box_needed() {
  ! contained || return 1
  [[ $(. /etc/os-release && echo "${ID:-}") == steamos ]] && return 0
  [[ -e /run/ostree-booted ]] || return 1
  local tool
  for tool in cc glslangValidator rustup cargo; do
    command -v "$tool" >/dev/null || return 0
  done
  return 1
}

enter_box() {
  command -v distrobox >/dev/null ||
    stop "Install Distrobox first: on this system WingVIn builds in a box of its own."
  local script reply reported code=0
  if [[ -f ${BASH_SOURCE[0]:-} ]]; then
    script=$(<"${BASH_SOURCE[0]}")
  elif [[ -n ${BASH_EXECUTION_STRING:-} ]]; then
    script=$BASH_EXECUTION_STRING
  else
    stop "Run install.sh from its file."
  fi
  if ! distrobox list --no-color | awk -F'|' -v box="$box" '{ gsub(/ /, "", $2) } $2 == box { found = 1 } END { exit !found }'; then
    step "Setting up the $box Distrobox to build in"
    local nvidia=()
    # Without /usr/lib32, Distrobox 1 puts the 32-bit libraries where the 64-bit ones belong.
    ! compgen -G '/usr/lib*/libGLX_nvidia.so.0' >/dev/null || nvidia=(--nvidia --pre-init-hooks 'mkdir -p /usr/lib32')
    distrobox create --yes --name "$box" --image "$box_image" "${nvidia[@]}" --init-hooks "touch $box_mark" >&2 ||
      stop "Could not create the $box Distrobox."
  fi
  reply=$(mktemp "$HOME/.pengvin-install.XXXXXXXX")
  trap 'rm -f -- "$reply"' EXIT
  distrobox enter -n "$box" -- /bin/bash -c '
    reply=$1; shift
    report_exit() { echo "$?" >"$reply"; }
    trap report_exit EXIT
  '"$script" install.sh "$reply" "$@" || code=$?
  if [[ $code == 1 ]] && read -r reported <"$reply"; then
    case $reported in 12|14|20|30|40) code=$reported ;; esac
  fi
  exit "$code"
}

own_box() {
  [[ ${CONTAINER_ID:-} == "$box" ]] && contained || return 1
  [[ -e $box_mark ]] && command -v pacman >/dev/null && return 0
  printf 'The %s Distrobox was not made by this installer, so it installs nothing in it.\n' "$box" >&2
  return 1
}

box_tools() {
  local listed lacking
  listed=$(pacman -T "${box_packages[@]}") && return 0
  mapfile -t lacking <<<"$listed"
  step "Installing the build tools in the $box Distrobox"
  sudo -n pacman -Syu --needed --noconfirm "${lacking[@]}" >&2 || stop "Could not install the build tools."
}

find_radicle() {
  local folder folders
  if ! rad=$(command -v rad); then
    # The box sees the host's home folder, not Homebrew's or the system's programs.
    [[ ${CONTAINER_ID:-} != "$box" ]] || ! contained ||
      stop "Radicle is not visible in the $box Distrobox: install it with the command in the README, which puts it in ~/.radicle/bin."
    stop "Install Radicle to get WingVIn updates."
  fi
  IFS=: read -ra folders <<<"$PATH"
  for folder in "${folders[@]}"; do
    if [[ $folder == /* && -x $folder/rad && -x $folder/git-remote-rad ]]; then
      rad=$folder/rad
      break
    fi
  done
  rad_shown=rad
  [[ $rad -ef $1 ]] || rad_shown=$rad
  [[ $rad_shown != "$HOME"/* ]] || rad_shown="~${rad_shown#"$HOME"}"
}

require_build_tools() {
  if ! command -v cc >/dev/null; then
    local id
    for id in $(. /etc/os-release && echo "${ID:-} ${ID_LIKE:-}"); do
      case $id in
        arch | cachyos | manjaro | endeavouros) stop "Install GCC first: sudo pacman -S --needed gcc" ;;
        fedora | nobara | rhel | centos) stop "Install GCC first: sudo dnf install gcc" ;;
        debian | ubuntu | linuxmint | pop) stop "Install GCC first: sudo apt install gcc" ;;
      esac
    done
    stop "Install a C compiler first."
  fi
  if [[ -f $build/crates/pengvin-gpu/build.rs ]] && ! command -v glslangValidator >/dev/null; then
    local id
    for id in $(. /etc/os-release && echo "${ID:-} ${ID_LIKE:-}"); do
      case $id in
        arch | cachyos | manjaro | endeavouros) stop "Install glslang: sudo pacman -S --needed glslang" ;;
        fedora | nobara | rhel | centos) stop "Install glslang: sudo dnf install glslang" ;;
        debian | ubuntu | linuxmint | pop) stop "Install glslang: sudo apt install glslang-tools" ;;
      esac
    done
    stop "Install glslangValidator to compile the shaders."
  fi
  if ! command -v rustup >/dev/null || ! command -v cargo >/dev/null; then
    stop "Install Rustup first: https://rustup.rs"
  fi
}

start_node() {
  [[ $sources == false && $started == false ]] || return 1
  started=true
  # The node outlives a switch of the graphics driver. If it inherits one of the driver's fences, the kernel crashes when it ends.
  (
    for file in /proc/"$BASHPID"/fd/*; do file=${file##*/}; ((file < 3)) || exec {file}>&-; done
    exec setsid --wait timeout 30 "$rad" node start </dev/null >/dev/null 2>&1
  )
}

# A developer's own host instead of Radicle: its main and unstable branches are kept in a bare mirror, unsigned.
sync_mirror() {
  progress sync
  [[ -d $store ]] || git init -q --bare "$store" || stop "Cannot create $store" 30
  local name quiet
  # A branch the host no longer carries must not keep the commit an earlier fetch left.
  for name in main unstable; do
    git -C "$store" update-ref -d "refs/heads/$name" || stop "Cannot clear the earlier $name release from $store." 30
  done
  if [[ $fetch != git && $fetch != gh ]]; then
    bash -c "$fetch" fetch "$store" "$host" >&2 || stop "Could not fetch WingVIn from $host." 20
    return
  fi
  [[ $fetch == git ]] || command -v gh >/dev/null || stop "Install the GitHub CLI (gh) first."
  # A host may carry only main: the unstable channel then has no release.
  for name in main unstable; do
    quiet=/dev/stderr
    [[ $name == main ]] || quiet=/dev/null
    if [[ $fetch == gh ]]; then
      git -C "$store" -c credential.helper= -c 'credential.helper=!gh auth git-credential' -c fetch.fsckObjects=true \
        fetch -q --no-tags "$host" "+refs/heads/$name:refs/heads/$name" >&2
    else
      git -C "$store" -c fetch.fsckObjects=true fetch -q --no-tags "$host" "+refs/heads/$name:refs/heads/$name" >&2
    fi 2>"$quiet" || [[ $name == unstable ]] || stop "Could not fetch WingVIn from $host." 20
  done
}

fetch_signed_http() {
  local url=$1 prefix=refs/namespaces/$delegate/refs tip parent release_id identity
  printf '%s\n' '-----BEGIN PUBLIC KEY-----' 'MCowBQYDK2VwAyEAXuTCGhW0llFE1Mc4o1AM+Hi7NG7XFqrWxou2vnM0Z8o=' '-----END PUBLIC KEY-----' >"$mirror/delegate.pem" || return 1
  git init -q --bare --initial-branch=main --template= "$store" || return 1
  LC_ALL=C timeout --foreground -k 3 "${2:-1200}" git -C "$store" -c credential.helper= -c fetch.fsckObjects=true \
    -c http.followRedirects=false -c http.lowSpeedLimit=512 -c http.lowSpeedTime=20 fetch --prune --progress --no-tags --no-write-fetch-head \
    --no-recurse-submodules --no-auto-maintenance "$url" "+$prefix/*:$prefix/*" || return 1
  tip=$(git -C "$store" rev-parse --verify "$prefix/rad/sigrefs^{commit}") || return 1
  git -C "$store" cat-file blob "$tip:refs" >"$mirror/refs" &&
    git -C "$store" cat-file blob "$tip:signature" >"$mirror/signature" &&
    openssl pkeyutl -verify -pubin -rawin -inkey "$mirror/delegate.pem" -sigfile "$mirror/signature" -in "$mirror/refs" || return 1
  [[ $(awk '$2 == "refs/rad/root" {print $1}' "$mirror/refs") == d46a0e37432b76d7589eca41e84a4f349a6ab68d ]] || return 1
  parent=$(awk '$2 == "refs/rad/sigrefs-parent" {print $1}' "$mirror/refs")
  [[ $parent =~ ^[0-9a-f]{40}$ && $parent == "$(git -C "$store" rev-parse "$tip^")" ]] || return 1
  git -C "$store" for-each-ref --format='%(objectname) %(refname:strip=3)' "$prefix/" | \
    awk '$2 != "refs/rad/sigrefs"' | sort >"$mirror/actual" || return 1
  awk '$2 != "refs/rad/sigrefs-parent"' "$mirror/refs" | sort >"$mirror/signed" || return 1
  cmp -s "$mirror/signed" "$mirror/actual" || return 1
  release_id=$(git -C "$store" rev-parse --verify "$prefix/heads/main^{commit}") || return 1
  identity=$(git -C "$store" rev-parse --verify "$prefix/rad/id^{commit}") || return 1
  git -C "$store" merge-base --is-ancestor "$stable_base" "$release_id" &&
    git -C "$store" update-ref refs/heads/main "$release_id" &&
    git -C "$store" update-ref refs/rad/id "$identity" || return 1
  signed=$tip
}

# The signed state $https_seed has. This is all a check asks of it when that state is already here.
ask_https() {
  timeout --foreground -k 1 5 git -c credential.helper= -c http.followRedirects=false ls-remote "https://$https_seed/$rid.git" \
    "refs/namespaces/$delegate/refs/rad/sigrefs" 2>/dev/null | awk '{ print $1; exit }'
}

# Whether the signed state here is that one or a later one.
has_state() {
  [[ -n $signed && $1 =~ ^[a-f0-9]{40}$ ]] && { [[ $1 == "$signed" ]] || git -C "$store" merge-base --is-ancestor "$1" "$signed" 2>/dev/null; }
}

# Kept apart from Radicle's storage, which only its node writes, but the objects already there are used from it.
fetch_https() (
  local known=$signed limit=1200 lock cached
  mkdir -p "$https_store/verify" || return 1
  exec {lock}>>"$https_store/verify/lock" || return 1
  flock -n "$lock" || return 1
  git init -q --bare --initial-branch=main --template= "$https_store" 2>/dev/null || return 1
  store=$https_store mirror=$https_store/verify
  if [[ -d $node_store/objects ]]; then
    limit=30
    printf '%s\n' "$node_store/objects" >"$store/objects/info/alternates.new" &&
      mv -f "$store/objects/info/alternates.new" "$store/objects/info/alternates" || return 1
  fi
  cached=$(git -C "$store" rev-parse --verify -q 'refs/pengvin/signed^{commit}') || cached=
  fetch_signed_http "https://$https_seed/$rid.git" "$limit" >&2 || return 1
  has_state "${known:-$signed}" && has_state "${cached:-$signed}" &&
    git -C "$store" update-ref refs/pengvin/signed "$signed" "$cached"
)

not_synced() {
  stop "Could not sync WingVIn. Check your connections with '$rad_shown node status'." 20
}

sync_installer() {
  local seed=z6MkoD4tKh4U8QKLQi5c91QMrAPJNVKsXEmfXEWHnZN5YenP peers=()
  stable_base=bd66bedcb0c35edd55cee7e90a3a0a9e207dce47
  if [[ ! -d $store ]]; then
    timeout --foreground 20 "$rad" seed --no-fetch --scope followed "rad:$rid" >&2 || :
  fi
  if timeout --foreground 4 "$rad" node connect --timeout 3s "$seed@seed.radicle.garden:8776" 2>/dev/null | grep '^✓' >/dev/null; then
    peers=(--seed "$seed")
  fi
  if timeout --foreground -k 3 45 "$rad" sync --fetch --replicas 1 --max-replicas 3 "${peers[@]}" --timeout 30s --signed-refs-feature-level parent "rad:$rid" >&2 &&
    [[ -d $store ]] && (read_signed && revision main >/dev/null); then
    return
  fi
  if [[ -d $store ]] && (read_signed && revision main >/dev/null); then
    progress cached
    return
  fi
  progress https
  rad_store=$store
  mirror=$(mktemp -d "${rad_store%/*}/../.pengvin.XXXXXXXX")
  trap "$(printf 'rm -rf -- %q' "$mirror")" EXIT
  store=$mirror/$https_seed
  step "Fetching signed source from $https_seed"
  fetch_signed_http "https://$https_seed/$rid.git" ||
    stop "No Radicle node supplied a verified release. Check your connection and try again." 20
}

sync_release() {
  if [[ -n $host ]]; then sync_mirror; return; fi
  progress sync
  if [[ $installer == true ]]; then sync_installer; return; fi
  store=$node_store mirror=
  # A node that was offline works through the network's backlog first, and answers nothing until it is done.
  # A stopped node refuses at once.
  local asked started=false limit=120 give_up=$((SECONDS + 180)) peers=() reply code settled tip= node=true patience=180
  if [[ $sources == true ]]; then
    limit=45 give_up=0 peers=(--max-replicas 3)
  elif [[ ${1:-} == retry ]]; then
    limit=15 give_up=0 peers=(--max-replicas 3)
  fi
  [[ $sources == true ]] || tip=$(ask_https) || tip=
  # The release can come from $https_seed then, without a node that is busy or does not start.
  [[ -z $tip ]] || patience=15
  until asked=$SECONDS; timeout "$patience" "$rad" node status --only nid >/dev/null 2>&1; do
    if ((SECONDS - asked < 5)); then
      start_node && continue
      [[ -n $tip ]] || stop "Start Radicle with '$rad_shown node start'."
    elif [[ -z $tip ]]; then
      ((SECONDS < give_up)) || stop "Radicle is still catching up with its network. Try again in a few minutes." 20
      continue
    fi
    node=false
    break
  done
  if [[ $node == true && ! -d $store ]]; then
    [[ $sources == false ]] || return 0
    until asked=$SECONDS; timeout "$patience" "$rad" seed --no-fetch --scope followed "rad:$rid" >&2; do
      if [[ -n $tip ]]; then
        node=false
        break
      fi
      ((SECONDS - asked >= 5)) || stop "Could not add WingVIn to Radicle." 20
      ((SECONDS < give_up)) || stop "Radicle is still catching up with its network. Try again in a few minutes." 20
    done
  fi
  # Seeds are tried one at a time, each for the whole timeout, so a long one lets a dead seed use up the limit.
  # Every run looks up the seeds again, so one found since the last run gets its turn.
  settled=$((SECONDS + 20))
  [[ -z $tip || ! -d $store ]] || limit=20
  while [[ $node == true ]]; do
    code=0
    reply=$(timeout --foreground -k 3 "$limit" "$rad" sync --fetch --replicas 1 "${peers[@]}" --timeout 10s --signed-refs-feature-level parent "rad:$rid" 2>&1) || code=$?
    printf '%s\n' "$reply" >&2
    if ((code == 0)); then
      # `rad sync` also exits with 0 when no seed answered.
      if ((give_up == 0)) || [[ $reply == *'✓ Target met'* ]]; then break; fi
      if [[ -d $store ]] && ((SECONDS >= settled)); then break; fi
    fi
    # $https_seed has an answer already.
    [[ -z $tip ]] || break
    ((SECONDS < give_up)) || not_synced
    sleep 3
  done
  [[ $sources == false ]] || return 0
  # A seed can be behind, so only a second source makes the release here the newest one.
  confirmed=false
  read_signed
  if [[ -n $tip ]]; then
    if ! has_state "$tip"; then
      fetch_https || :
      store=$node_store mirror=
      read_signed
    fi
    ! has_state "$tip" || confirmed=true
  fi
  [[ -n $signed ]] || not_synced
}

read_signed() {
  [[ -z $host && -z $mirror ]] || return 0
  local tip
  signed=
  if [[ -d $store ]]; then
    signed=$("$rad" inspect --sigrefs "rad:$rid" | awk -v key="$delegate" '$1 == key && $3 == "parent" { print $2 }') &&
      [[ $signed =~ ^[a-f0-9]{40}$ ]] || stop "Radicle could not verify the release signature." 20
  fi
  tip=$(git -C "$https_store" rev-parse --verify -q "refs/pengvin/signed^{commit}" 2>/dev/null) || return 0
  if [[ $tip != "$signed" ]] && { [[ -z $signed ]] || git -C "$https_store" merge-base --is-ancestor "$signed" "$tip" 2>/dev/null; }; then
    store=$https_store mirror=$https_store/verify signed=$tip
  fi
}

revision() {
  local commit base=$stable_base
  if [[ $1 == unstable ]]; then base=$unstable_base; fi
  if [[ -n $host ]]; then
    commit=$(git -C "$store" rev-parse --verify -q "refs/heads/$1^{commit}") || return 20
  else
    commit=$(git -C "$store" cat-file blob "$signed:refs" | awk -v ref="refs/heads/$1" '$2 == ref { print $1 }') &&
      [[ $commit =~ ^[a-f0-9]{40}$ ]] || return 20
  fi
  # Another host's history need not share Radicle's signed releases.
  [[ -n $host ]] || git -C "$store" merge-base --is-ancestor "$base" "$commit" 2>/dev/null || return 20
  echo "$commit"
}

check_revision() {
  local attempt
  previous=$(git -C "$src" rev-parse --verify -q "$refs/$branch" 2>/dev/null) || previous=
  if [[ -n $host ]]; then
    # A developer's host is taken as it is: no signature, and it may rewrite its history.
    release=$(revision "$branch") || stop "$host has no $branch branch." 20
    return 0
  fi
  for attempt in first retry; do
    if [[ $attempt == retry ]]; then
      [[ $sources == false && $synced == true ]] || break
      sync_release retry
      read_signed
    fi
    release=$(revision "$branch") || continue
    if [[ -z $previous ]] || git -C "$store" merge-base --is-ancestor "$previous" "$release" 2>/dev/null; then
      return 0
    fi
    git -C "$src" merge-base --is-ancestor "$release" "$previous" 2>/dev/null ||
      stop "This release does not follow your last verified update." 30
  done
  [[ -n $release ]] || stop "No recent release could be verified." 20
  stop "Only an older version is available." 20
}

repository() {
  [[ $(git -C "$1" rev-parse --is-inside-work-tree --show-prefix 2>/dev/null) == true ]]
}

prepare_source() {
  local kept
  if [[ -e $src || -L $src ]] && ! { repository "$src" && git -C "$src" fsck --full --no-dangling --no-progress >/dev/null 2>&1; }; then
    kept=$src.$(date +%Y%m%d-%H%M%S)
    mv -T "$src" "$kept" || stop "Cannot move $src out of the way." 30
    printf 'The damaged checkout was moved to %s.\n' "$kept" >&2
  fi
  if [[ ! -e $src ]]; then
    git init -q "$src" || stop "Cannot create $src" 30
  fi
}

fetch_commit() {
  git -C "$src" cat-file -e "$1^{commit}" 2>/dev/null && return 0
  if [[ -n $host || -n $mirror ]]; then
    git -C "$src" -c fetch.fsckObjects=true fetch -q --no-tags --no-write-fetch-head "$store" "$1" ||
      stop "Could not read the source from ${host:-Radicle}." 20
    return
  fi
  git -C "$src" -c fetch.fsckObjects=true fetch -q --no-tags --no-write-fetch-head --no-recurse-submodules \
    "rad://$rid/$delegate" "$1" || stop "Could not read the signed source from Radicle." 20
}

fetch_source() {
  local target=${restore:-$release}
  progress verify "${target:0:12}"
  fetch_commit "$release"
  [[ -z $host ]] || return 0
  local head other channel=main
  head=$(installed_commit) || return 0
  # A build installed from another host need not be in Radicle's history: the release replaces it.
  [[ -z $(git -C "$src" for-each-ref --points-at "$head" refs/pengvin-host/) ]] || return 0
  if [[ $head == "$previous" ]] || git -C "$src" merge-base --is-ancestor "$head" "$release"; then
    return
  fi
  if [[ $branch == main ]]; then channel=unstable; fi
  if ! other=$(git -C "$src" rev-parse --verify -q "refs/pengvin/$channel"); then
    other=$(revision "$channel") || stop "No recent release could be verified for $channel." 20
    git -C "$store" merge-base --is-ancestor "$head" "$other" || stop "The installed build is not in the $channel history." 30
    git -C "$src" update-ref "refs/pengvin/$channel" "$head" || stop "Cannot save the $channel revision." 30
    other=$head
  fi
  if [[ $head != "$other" ]]; then
    local restored
    restored=$(git -C "$src" rev-parse --verify -q refs/pengvin/restored) || restored=
    [[ $head == "$restored" && -n $other ]] && git -C "$src" merge-base --is-ancestor "$head" "$other" ||
      stop "The release does not follow the installed build." 30
  fi
  git -C "$src" merge-base "$head" "$release" >/dev/null || stop "The channels have no shared history." 30
}

save_revision() {
  local action="delete $refs/restored"
  if [[ -n $restore ]]; then action="update $refs/restored $restore"; fi
  git -C "$src" update-ref --stdin <<EOF || stop "Cannot save the $branch revision." 30
update $refs/$branch $tip
$action
EOF
}

open_installed() {
  local reply pid ready
  exec {reply}< <(exec setsid "$pengvin" gui --report-opened 0>&1 1>/dev/null 2>&1 9>&-)
  pid=$!
  if IFS= read -r -n 1 -t 30 ready <&"$reply" && [[ $ready == $'\1' ]]; then
    exec {reply}<&-
    opened=true
    return 0
  fi
  exec {reply}<&-
  kill -KILL "$pid" 2>/dev/null || :
  wait "$pid" 2>/dev/null || :
  return 1
}

install_release() {
  local kept current=$data/current code=0 previous= legacy=false
  kept=$(readlink "$current") || kept=
  rm -rf -- "$build"
  git clone -q --local --no-checkout "$src" "$build" && git -C "$build" checkout -q --detach "$release" ||
    stop "Cannot check out the signed source." 30
  require_build_tools
  [[ $clean == false ]] || clean_builds
  if [[ -f $build/scripts/install-release.sh ]]; then
    (cd "$build" && bash scripts/install-release.sh "$target" "$report") || code=$?
  else
    legacy=true
    if [[ -n $kept && -d $current ]]; then
      previous=$(readlink -f "$current")
      rm -rf -- "$data/staging/previous"
      cp -al -- "$previous" "$data/staging/previous" || stop "Cannot keep the installed version." 40
    fi
    (build_release) || code=$?
  fi
  progress confirm
  if ((code == 0)) && installed && "$pengvin" --version >/dev/null; then
    if $legacy; then
      if [[ -n $restore ]]; then
        git -C "$src" checkout -q --detach "$release" || code=30
      fi
      rm -rf -- "$data/staging/old-source"
      if ((code == 0)) && [[ -e $data/build ]]; then mv -T "$data/build" "$data/staging/old-source" || code=40; fi
      if ((code == 0)) && ! mv -T "$build" "$data/build"; then
        [[ ! -e $data/staging/old-source ]] || mv -T "$data/staging/old-source" "$data/build"
        code=40
      fi
    fi
    if ! $legacy && [[ $mode == install && -n ${WAYLAND_DISPLAY:-}${DISPLAY:-} ]]; then
      record_channel
      open_installed || code=40
    fi
    if ((code == 0)); then
      rm -rf -- "$data/staging/previous" "$data/staging/old-source"
      return 0
    fi
  fi
  if [[ -n $kept ]]; then
    if [[ -n $previous && ! -e $previous ]]; then mv -T "$data/staging/previous" "$previous"; fi
    ln -sfT "$kept" "$data/.current" && mv -T "$data/.current" "$current" || stop "Cannot restore the previous version." 40
  elif [[ -L $current ]]; then
    rm -f -- "$current"
  fi
  ((code == 0)) || exit "$code"
  stop "The new version did not start." 40
}

fetch_crates() {
  local command=(cargo fetch --locked --target x86_64-unknown-linux-gnu)
  (cd "$build" && "${command[@]}" --offline) >/dev/null 2>&1 && return
  step "Downloading what the build needs"
  (cd "$build" && "${command[@]}") >&2 && return
  step "Downloading again, one file at a time"
  (cd "$build" && CARGO_HTTP_MULTIPLEXING=false CARGO_NET_RETRY=10 CARGO_HTTP_TIMEOUT=60 "${command[@]}") >&2 ||
    stop "Could not download what the build needs. Check your connection and try again." 20
}

build_release() {
  progress build
  fetch_crates
  step "Building WingVIn"
  local jobs=() count
  if [[ $installer == true && -z ${CARGO_BUILD_JOBS:-} ]]; then
    count=$(awk '/^MemAvailable:/ {print int($2 / 2097152)}' /proc/meminfo)
    if ((count < 1)); then count=1; fi
    if ((count > 8)); then count=8; fi
    if ((count < $(nproc))); then jobs=(--jobs "$count"); fi
  fi
  local features=()
  if grep -q '^interpreted = ' "$build/apps/pengvin/Cargo.toml"; then features=(--no-default-features --features launcher); fi
  (cd "$build" && CARGO_TARGET_DIR=$target cargo build --release --locked -p pengvin "${features[@]}" "${jobs[@]}") || stop "Build failed." 40
  "$target/release/pengvin" --version >/dev/null || stop "The new build does not start." 40
  progress install
  # Cheat Menu and Villain Wear build here only when switched on; the launcher builds the others
  # when a player switches them on.
  if [[ $("$target/release/pengvin" install --help 2>/dev/null) == *--source* ]]; then
    "$target/release/pengvin" install --source "$build" || stop "Installation failed." 40
  else
    install_older
  fi
}

# Cargo keeps every earlier build of WingVIn's own crates in the target folder, and each update adds
# another. With --clean-builds cargo removes them first; the crates WingVIn uses from crates.io stay.
# A failed clean leaves at most part of them, which the build makes again, so the update goes on.
clean_builds() {
  local folder command
  for folder in "$target" "$data/target"; do
    [[ -d $folder && ! -L $folder && ! -L $build ]] || continue
    command=(cargo clean --release --workspace --locked --offline --manifest-path "$build/Cargo.toml" --target-dir "$folder")
    step "Removing earlier builds: ${command[*]}"
    (cd "$build" && "${command[@]}") >&2 || printf 'Earlier builds were not removed.\n' >&2
  done
}

# Builds before on-demand mod builds take no --source: build their mods here, as they expect.
install_older() {
  local id mods=()
  for id in villain-wear cheat-menu; do
    grep -q "\"mods/$id\"" "$build/Cargo.toml" && mods+=(-p "$id")
  done
  if ((${#mods[@]})); then
    step "Building built-in mods"
    (cd "$build" && CARGO_TARGET_DIR=$target cargo build --release --locked "${mods[@]}") || stop "Build failed." 40
  fi
  local kerosene=()
  if [[ -f $build/mods/kerosene/Cargo.toml ]] && build_kerosene; then
    kerosene=(--kerosene "$build/mods/kerosene")
  fi
  "$target/release/pengvin" install ${kerosene[@]+"${kerosene[@]}"} || stop "Installation failed." 40
}

build_kerosene() {
  local cxx=${CXX:-c++}
  if ! command -v "${cxx%% *}" >/dev/null; then
    printf 'No C++ compiler found, so Kerosene is not installed.\n' >&2
    return 1
  fi
  step "Building Kerosene"
  (cd "$build" && CARGO_TARGET_DIR=$target cargo build --release --locked -p kerosene) && return
  printf 'Kerosene did not build, so it is not installed.\n' >&2
  return 1
}

installed_commit() {
  local current
  current=$(readlink -f "$data/current") || return 1
  current=${current##*/}
  current=${current%%-*}
  [[ $current =~ ^[a-f0-9]{12}$ ]] && git -C "$src" rev-parse --verify -q "$current^{commit}"
}

record_channel() {
  local folder
  folder=$(readlink -f "$data/current") || return 0
  printf '%s %s\n' "$branch" "$release" >"$folder/.channel" && mv -f "$folder/.channel" "$folder/channel" || :
}

installed() {
  local current
  current=$(readlink -f "$data/current") || return 1
  [[ -x $pengvin && -s $pengvin && ${current##*/} == "${release:0:12}-"* ]]
}

main() {
  [[ $(uname -sm) == 'Linux x86_64' ]] || stop "WingVIn runs on x86-64 Linux, and this is $(uname -sm)"
  [[ $(id -u) != 0 ]] || stop "Run this as your own user, not as root."
  local data=${XDG_DATA_HOME:-}
  [[ $data == /* ]] || data=$HOME/.local/share
  data=$data/WingVIn
  local src=$data/src build=$data/staging/source target=$data/staging/target pengvin=$data/current/pengvin mode=install report= tool release
  local branch=main option tip restore= history=false sources=false refresh=false synced=false confirmed=true opened=false store signed previous
  local rad rad_shown typed clean=false host= fetch=git refs=refs/pengvin installer=false mirror= rad_store= node_store= https_store=
  local args=("$@") boxed=false
  case ${1:-} in
    install | --check | --update) mode=$1; shift ;;
  esac
  for option; do
    case $option in
      --unstable) branch=unstable ;;
      --progress) report=--progress ;;
      --installer) installer=true ;;
      --clean-builds) [[ $mode != --check ]] || stop "Cleaning builds requires an update."; clean=true ;;
      --refresh) [[ $mode == --check ]] || stop "Refresh requires an update check."; refresh=true ;;
      --sources) [[ $mode == --check ]] || stop "Sources require an update check."; sources=true ;;
      --history) [[ $mode == --check ]] || stop "History requires an update check."; history=true ;;
      --host=*)
        host=${option#*=}
        [[ $host =~ ^[A-Za-z0-9/] && $host != *[[:space:]]* ]] || stop "Invalid update address."
        ;;
      --fetch=*) fetch=${option#*=}; [[ -n $fetch ]] || stop "Invalid fetch command." ;;
      --restore=*)
        restore=${option#*=}
        [[ $mode == --update && $restore =~ ^[a-f0-9]{40}$ ]] || stop "Invalid build ID." 30
        ;;
      *) stop "Unknown update option: $option" ;;
    esac
  done
  if [[ $installer == true ]]; then
    [[ $mode == --update && -z $host && -z $restore && $branch == main ]] || stop "The installer requires the signed stable channel."
  fi
  typed=$(command -v rad) || typed=
  PATH=${RAD_HOME:-$HOME/.radicle}/bin:${CARGO_HOME:-$HOME/.cargo}/bin:$PATH
  if [[ $mode != --check ]] && box_needed; then
    enter_box "${args[@]}"
  fi
  if [[ $mode != --check ]] && own_box; then
    PATH=${RAD_HOME:-$HOME/.radicle}/bin:/usr/local/bin:/usr/bin:${CARGO_HOME:-$HOME/.cargo}/bin
    unset CC CXX CPATH CMAKE_PREFIX_PATH PKG_CONFIG_PATH LIBRARY_PATH LD_LIBRARY_PATH
    box_tools
    boxed=true
  fi
  for tool in git timeout flock awk; do
    command -v "$tool" >/dev/null || stop "Install $tool first."
  done
  if [[ -n $host ]]; then
    # Each host has its own mirror, so switching hosts never answers with another host's release.
    store=$data/mirrors/$(printf %s "$host" | git hash-object --stdin) refs=refs/pengvin-host
  else
    find_radicle "$typed"
    store=$("$rad" self --home 2>/dev/null)/storage/$rid || stop "Set up Radicle with '$rad_shown auth'."
    node_store=$store https_store=$data/mirrors/radicle
  fi
  if [[ $mode != --check ]]; then
    mkdir -p "$data/staging"
    exec 9>>"$data/update.lock"
    flock -n 9 || stop "Another update is running." 14
    if [[ -d $src/target && ! -L $src/target && ! -e $target ]]; then
      mv -T "$src/target" "$target" 2>/dev/null || :
    fi
  fi
  [[ $mode != install ]] || step "Looking for the latest signed release"
  if [[ $refresh == true || $mode == --update && -z $restore || $mode == install && ! -d $store ]]; then
    sync_release
    synced=true
  fi
  read_signed
  [[ -d $store ]] || stop "Check for updates to download WingVIn." 20
  if [[ $sources == true ]]; then
    printf '%s\0' "$store"
    for branch in main unstable; do
      (check_revision && printf '%s\0' "$release") || :
    done
    return
  fi
  check_revision
  [[ $confirmed == true ]] || ! installed || not_synced
  if [[ $mode == --check ]]; then
    echo "$release"
    if [[ $history == true ]]; then
      git -C "$store" log -z --first-parent --no-show-signature --format='%H%x09%cs%x09%s%x09%B' "$release" -- ||
        stop "Cannot read the $branch history." 30
    fi
    return
  fi
  prepare_source
  fetch_source
  tip=$release
  if [[ -n $restore ]]; then
    git -C "$src" rev-list --first-parent --skip=1 "$tip" -- | grep -Fx "$restore" >/dev/null ||
      stop "That build is not in the $branch history." 30
    release=$restore
  fi
  if [[ -n $rad_store && ! -e $rad_store && ! -L $rad_store ]]; then
    mv -nT "$store" "$rad_store" || stop "Cannot save WingVIn in Radicle." 30
  fi
  save_revision
  if ! installed || ! "$pengvin" --version >/dev/null; then
    install_release
  elif [[ $installer == true || $boxed == true && $mode == install ]]; then
    if [[ $boxed == true || ! -f ${data%/*}/applications/wingvin.desktop ]]; then
      progress install
      "$pengvin" install || stop "Installation failed." 40
    fi
  fi
  record_channel
  [[ $mode == install ]] || return 0
  exec 9>&-
  if [[ -n ${WAYLAND_DISPLAY:-}${DISPLAY:-} ]]; then
    $opened || setsid -f "$pengvin" gui </dev/null >/dev/null 2>&1
    step "WingVIn is open, and it is in your application menu from now on"
  else
    step "WingVIn is in your application menu"
  fi
}

main "$@"
