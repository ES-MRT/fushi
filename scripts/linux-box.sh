#!/bin/sh
# Fushi's Linux box: a container on the podman machine with BK's nix shell, a
# headless sway (pixman), Mesa's lavapipe for Vulkan, and wayvnc on
# 127.0.0.1:5902. Fushi and BarrierKit are mounted side by side, as the README's
# way 1 clones them. docs/testing.md, "First launch on Linux", says how to use it.
set -eu
export PATH=/opt/podman/bin:$PATH
NAME=fushi-dev
SRC=$(cd "$(dirname "$0")/../.." && pwd)
PROFILE=/root/.nix-profile
SHELL_REF=git+file:///src/barrierkit

in_box() { podman exec -w /src/fushi "$NAME" "$@"; }
# BK's dev shell sets the library path, the fonts and Mesa's Vulkan drivers.
in_shell() { in_box nix develop "$SHELL_REF" -c "$@"; }

up() {
	podman machine list --format '{{.Running}}' | grep -q true || podman machine start
	# bwrap mounts a private /proc for each thumbnailer, which SELinux's container label and podman's /proc masks forbid;
	# GVfs shows its mounts through FUSE, which needs /dev/fuse and SYS_ADMIN in the container's user namespace.
	podman container exists "$NAME" || podman run -d --init --name "$NAME" -p 127.0.0.1:5902:5900 \
		--security-opt label=disable --security-opt unmask=ALL --device /dev/fuse --cap-add SYS_ADMIN \
		-v "$SRC/fushi":/src/fushi -v "$SRC/barrierkit":/src/barrierkit \
		-v fushi-nix:/nix -v fushi-cache:/cache -w /src/fushi \
		-e CARGO_TARGET_DIR=/cache/target -e CARGO_HOME=/cache/cargo \
		-e NIX_CONFIG="experimental-features = nix-command flakes" \
		-e XDG_RUNTIME_DIR=/run/user/0 -e WAYLAND_DISPLAY=wayland-1 \
		-e DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/0/bus \
		-e XDG_DATA_DIRS=$PROFILE/share -e XDG_CURRENT_DESKTOP=sway -e GIO_EXTRA_MODULES=$PROFILE/lib/gio/modules \
		docker.io/nixos/nix sleep infinity
	podman start "$NAME" >/dev/null
	in_box sh -c "command -v sway >/dev/null" || in_box nix profile add \
		nixpkgs#sway nixpkgs#wayvnc nixpkgs#grim nixpkgs#wtype nixpkgs#dbus nixpkgs#procps \
		nixpkgs#shared-mime-info nixpkgs#adwaita-icon-theme \
		nixpkgs#gdk-pixbuf nixpkgs#imagemagick nixpkgs#bubblewrap
	in_box sh -c "command -v gio >/dev/null" || in_box nix profile add nixpkgs#gvfs nixpkgs#glib.bin nixpkgs#fuse3
	# The mounts belong to the macOS user; git (and nix's git+file) refuse them otherwise.
	in_box git config --global --get-all safe.directory | grep -qx '\*' || in_box git config --global --add safe.directory '*'
	# A container that stopped keeps the old sockets of the bus and sway; without sway running they are stale.
	in_box pgrep -x sway >/dev/null || in_box sh -c 'rm -rf /run/user/0 && mkdir -p -m700 /run/user/0'
	in_box test -S /run/user/0/bus || podman exec -d "$NAME" \
		dbus-daemon --nofork --config-file=$PROFILE/share/dbus-1/session.conf --address=unix:path=/run/user/0/bus
	in_box pgrep -x sway >/dev/null || podman exec -d -e WLR_BACKENDS=headless -e WLR_RENDERER=pixman \
		-e WLR_LIBINPUT_NO_DEVICES=1 "$NAME" sh -c 'exec sway >/tmp/sway.log 2>&1'
	until in_box test -S /run/user/0/wayland-1; do sleep 1; done
	# Sway gives a tiled window server-side decorations, and BK then hides its title bar and toolbar; a floating
	# window keeps the client-side ones GNOME and KDE Plasma give it.
	in_box sh -c 'export SWAYSOCK=$(echo /run/user/0/sway-ipc.*.sock); swaymsg -q output HEADLESS-1 resolution 1440x900 &&
		swaymsg -q "for_window [app_id=org.malaysia.Fushi] floating enable"'
	in_box pgrep -x wayvnc >/dev/null || podman exec -d "$NAME" sh -c 'exec wayvnc 0.0.0.0 5900 >/tmp/wayvnc.log 2>&1'
	echo "vnc://127.0.0.1:5902"
}

# What CI runs on Linux, on copies of two trees (a Fushi and a BarrierKit export, for example). Only the copies go
# when it ends: the target dir stays so the next run is warm. Each session has its own target dir (CHECK_ID): two
# checks sharing one deleted each other's build files. A target past CHECK_MAX_MB is removed when its check ends.
check() {
	usage="usage: CHECK_ID=<session> $0 check <fushi-tree> <barrierkit-tree>"
	fushi=$(cd "${1:?$usage}" && pwd)
	bk=$(cd "${2:?$usage}" && pwd)
	target=/cache/check-${CHECK_ID:?$usage}
	dir=/check.$$
	trap 'podman exec "$NAME" sh -c "rm -rf $dir; [ \$(du -sm $target | cut -f1) -le ${CHECK_MAX_MB:-8192} ] || rm -rf $target"' EXIT
	podman exec "$NAME" mkdir -p "$dir/fushi/.cargo" "$dir/barrierkit"
	tar -C "$fushi" --exclude ./target --exclude ./.git -cf - . | podman exec -i "$NAME" tar -xf - -C "$dir/fushi"
	tar -C "$bk" --exclude ./target --exclude ./.git -cf - . | podman exec -i "$NAME" tar -xf - -C "$dir/barrierkit"
	printf '[patch."https://github.com/Experust/barrierkit"]\nbk = { path = "%s/barrierkit/crates/bk" }\n' "$dir" |
		podman exec -i "$NAME" sh -c "cat >$dir/fushi/.cargo/config.toml"
	podman exec -w "$dir/fushi" -e CARGO_TARGET_DIR="$target" -e CARGO_INCREMENTAL=0 "$NAME" nix develop "$SHELL_REF" -c \
		sh -c 'cargo fmt --check && cargo clippy -- -D warnings && cargo test'
}

case "${1:-}" in
up) up ;;
check) shift; check "$@" ;;
build) in_shell cargo build --release ;;
# Fushi runs in the background inside the dev shell; its output goes to /tmp/fushi.log in the box.
start)
	shift
	podman exec -d -w /root "$NAME" sh -c "exec nix develop $SHELL_REF -c /cache/target/release/fushi $* >/tmp/fushi.log 2>&1"
	;;
stop) in_box pkill -x fushi || true ;;
# A throwaway SFTP server for Connect to Server: sftp://root@127.0.0.1:2222/ with a key made in the box, no password.
server)
	in_box sh -c 'mkdir -p /root/.ssh /var/empty /etc/ssh && touch /etc/ssh/sshd_config &&
		grep -q "^sshd:" /etc/passwd || echo "sshd:x:74:74::/var/empty:/bin/false" >>/etc/passwd
		[ -f /etc/ssh/host_key ] || ssh-keygen -q -t ed25519 -N "" -f /etc/ssh/host_key
		[ -f /root/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N "" -f /root/.ssh/id_ed25519
		cp /root/.ssh/id_ed25519.pub /root/.ssh/authorized_keys
		# The image locks root ("!"), which sshd refuses even for a key; "*" only has no password.
		shadow=$(cat /etc/shadow) && printf "%s\n" "${shadow/root:!/root:*}" >/etc/shadow
		pgrep -x sshd >/dev/null || $(readlink -f $(command -v sshd)) -p 2222 -o ListenAddress=127.0.0.1 -h /etc/ssh/host_key \
			-o PermitRootLogin=prohibit-password -o "Subsystem sftp internal-sftp"'
	;;
log) in_box cat /tmp/fushi.log ;;
shot) in_box grim - >"${2:?usage: $0 shot <file.png>}" ;;
# wtype makes a keyboard for each call; the pause lets the window get its keymap and focus before the keys.
keys) shift; in_box wtype -s 1000 "$@" ;;
sh) podman exec -it -w /src/fushi "$NAME" sh ;;
run) shift; in_box "$@" ;;
shell) shift; in_shell "$@" ;;
# The machine also runs malaysia-dev, so only the container stops.
down) podman stop "$NAME" ;;
*) echo "usage: $0 up|build|check <fushi-tree> <bk-tree>|start [args]|stop|server|log|shot <file.png>|keys <wtype args>|sh|run <cmd...>|shell <cmd...>|down" >&2; exit 2 ;;
esac
