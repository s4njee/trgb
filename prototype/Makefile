CFLAGS ?= -O2 -Wall -Wextra
PREFIX ?= $(HOME)/.local

trgb: trgb.c
	$(CC) $(CFLAGS) -o $@ $< -lm

install: trgb
	install -Dm755 trgb $(PREFIX)/bin/trgb
	install -Dm644 trgb.service $(HOME)/.config/systemd/user/trgb.service
	systemctl --user daemon-reload

clean:
	rm -f trgb

.PHONY: install clean
