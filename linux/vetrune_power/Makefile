KERNELRELEASE ?= $(shell uname -r)
KDIR ?= /lib/modules/$(KERNELRELEASE)/build

.PHONY: all modules clean modules_install
all: modules

modules clean modules_install:
	$(MAKE) -C "$(KDIR)" M="$(CURDIR)" $@
