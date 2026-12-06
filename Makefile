CARGO ?= cargo
PREFIX ?= $(HOME)/.local
BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
SYSTEMD_USER_DIR ?= $(if $(strip $(XDG_CONFIG_HOME)),$(XDG_CONFIG_HOME),$(HOME)/.config)/systemd/user
CARGO_TARGET_DIR ?= target
DESTDIR ?=

UNIT = $(DESTDIR)$(SYSTEMD_USER_DIR)/trgbd.service
DESKTOP = $(DESTDIR)$(DATADIR)/applications/trgb.desktop
ICONROOT = $(DESTDIR)$(DATADIR)/icons/hicolor
NOTICES = $(DESTDIR)$(DATADIR)/doc/trgb/THIRD_PARTY_NOTICES.md

.PHONY: all build check install uninstall clean
all: build

build:
	$(CARGO) build --workspace --release --locked --target-dir "$(CARGO_TARGET_DIR)"

check:
	$(CARGO) fmt --all --check
	$(CARGO) clippy --workspace --all-targets --locked
	$(CARGO) test --workspace --locked

install: build
	install -Dm755 "$(CARGO_TARGET_DIR)/release/trgbd" "$(DESTDIR)$(BINDIR)/trgbd"
	install -Dm755 "$(CARGO_TARGET_DIR)/release/trgb" "$(DESTDIR)$(BINDIR)/trgb"
	install -Dm644 packaging/trgbd.service "$(UNIT)"
	sed -i 's|^ExecStart=.*|ExecStart="$(BINDIR)/trgbd"|' "$(UNIT)"
	install -Dm644 packaging/trgb.desktop "$(DESKTOP)"
	sed -i 's|^Exec=.*|Exec="$(BINDIR)/trgb"|' "$(DESKTOP)"
	install -Dm644 packaging/icons/trgb.svg "$(ICONROOT)/scalable/apps/trgb.svg"
	install -Dm644 packaging/icons/trgb-16.png "$(ICONROOT)/16x16/apps/trgb.png"
	install -Dm644 packaging/icons/trgb-256.png "$(ICONROOT)/256x256/apps/trgb.png"
	install -Dm644 THIRD_PARTY_NOTICES.md "$(NOTICES)"
	@if test -z "$(DESTDIR)"; then systemctl --user daemon-reload; fi

uninstall:
	@if test -z "$(DESTDIR)" && systemctl --user is-active --quiet trgbd.service; then systemctl --user stop trgbd.service; fi
	@if test -z "$(DESTDIR)" && systemctl --user is-enabled --quiet trgbd.service; then systemctl --user disable trgbd.service; fi
	$(RM) -- "$(DESTDIR)$(BINDIR)/trgbd" "$(DESTDIR)$(BINDIR)/trgb" "$(UNIT)" "$(DESKTOP)" "$(NOTICES)"
	$(RM) -- "$(ICONROOT)/scalable/apps/trgb.svg" "$(ICONROOT)/16x16/apps/trgb.png" "$(ICONROOT)/256x256/apps/trgb.png"
	@if test -z "$(DESTDIR)"; then systemctl --user daemon-reload; fi

clean:
	$(CARGO) clean --target-dir "$(CARGO_TARGET_DIR)"
