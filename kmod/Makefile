# SPDX-License-Identifier: GPL-2.0-or-later
#
# Build:  make [KDIR=/lib/modules/<version>/build] [W=1] [LLVM=1]
# Clean:  make clean
# Test:   make test   (userspace unit tests for wb_pe.h and the installer, host gcc)
# Installer: make installer   (regenerates winbridge-kmod-installer.sh)

# KBUILD_EXTMOD, not KERNELRELEASE: dkms appends KERNELRELEASE= to our make.
ifneq ($(KBUILD_EXTMOD),)

obj-m := winbridge_binfmt.o

else

# /lib/modules, not /usr/lib/modules: the latter is missing on distros without merged /usr.
KDIR ?= /lib/modules/$(shell uname -r)/build
# A clang-built kernel (CONFIG_CC_IS_CLANG) needs LLVM=1; dkms >= 3 passes it, dkms 2.8 and plain make do not.
ifeq ($(origin LLVM),undefined)
KBUILD_LLVM := $(if $(shell grep -s '^CONFIG_CC_IS_CLANG=y' $(KDIR)/.config),LLVM=1)
endif
HOSTCC ?= gcc
TEST_CFLAGS := -Wall -Wextra -Werror -O1 -g -fsanitize=address,undefined \
	-fno-sanitize-recover=all

all:
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_LLVM) modules

clean:
	$(MAKE) -C $(KDIR) M=$(CURDIR) $(KBUILD_LLVM) clean
	rm -f test/pe_test

test/pe_test: test/pe_test.c wb_pe.h
	$(HOSTCC) $(TEST_CFLAGS) -I$(CURDIR) -o $@ $<

installer:
	sh mkinstaller.sh

test: test/pe_test
	./test/pe_test
	sh test/installer_test.sh

.PHONY: all clean test installer

endif
