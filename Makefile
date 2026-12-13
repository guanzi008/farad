.PHONY: all build check test pkg abi size bloat lint fmt flash info clean distclean doctor ports dock mount wire provision media help

all: build

build:
	@./farad build

check:
	@./farad check

test:
	@./farad test

pkg:
	@./farad pkg

abi:
	@./farad abi --check

size:
	@./farad size

bloat:
	@./farad bloat audit

lint:
	@./farad lint report

fmt:
	@./farad fmt

flash:
	@./farad flash

info:
	@./farad info

doctor:
	@./farad doctor

ports:
	@./farad ports

dock:
	@./farad dock

mount:
	@./farad mount

wire:
	@./farad wire

provision:
	@./farad provision

media:
	@./farad media

clean:
	@./farad clean

distclean:
	@./farad distclean

help:
	@./farad help
