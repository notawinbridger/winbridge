// SPDX-License-Identifier: GPL-2.0-or-later
/*
 * winbridge_binfmt - recognise Windows programs at execve() time and hand
 * them to the WinBridge userspace interpreter.
 *
 * This is a dispatcher, like binfmt_script and binfmt_misc: it inspects the
 * file header and, for a Windows GUI/CUI PE image (or a *.msi package),
 * restarts the exec with the first runner the caller can execute:
 *
 *  1. WinBridge (param "interpreter"):
 *	argv = [interpreter, path-of-program, original argv[1..]...]
 *  2. otherwise plain Wine (param "wine", a ':'-separated search list):
 *	argv = [wine, path-of-program, original argv[1..]...]
 *	argv = [wine, "msiexec", "/i", path-of-msi, original argv[1..]...]
 *	DLLs are not dispatched to plain Wine: it cannot run them.
 *
 * (original argv[0] dropped, as binfmt_misc does without the P flag).
 * Windows code never runs in the kernel; it runs in Wine in user space.
 * Anything not recognised, or with no runner installed, gets -ENOEXEC, so the
 * next handler (e.g. a binfmt_misc "MZ" rule) still gets its chance.
 *
 * load_winbridge() follows fs/binfmt_misc.c load_misc_binary() and
 * fs/binfmt_script.c load_script() of v6.18.66 and v7.3.6; the calls used
 * here are identical in both.
 */

#define pr_fmt(fmt) KBUILD_MODNAME ": " fmt

#include <linux/binfmts.h>
#include <linux/err.h>
#include <linux/file.h>
#include <linux/fs.h>
#include <linux/init.h>
#include <linux/limits.h>
#include <linux/minmax.h>
#include <linux/module.h>
#include <linux/slab.h>
#include <linux/string.h>
#include <linux/version.h>

#include "wb_pe.h"

static char *interpreter = "/usr/local/bin/winbridge-exec";
module_param(interpreter, charp, 0444);
MODULE_PARM_DESC(interpreter,
		 "WinBridge handler, tried first; empty to skip (default /usr/local/bin/winbridge-exec)");

static char *wine = "/usr/bin/wine:/usr/local/bin/wine:/opt/wine-stable/bin/wine:"
		    "/opt/wine-staging/bin/wine:/opt/wine-devel/bin/wine";
module_param(wine, charp, 0444);
MODULE_PARM_DESC(wine, "':'-separated Wine paths, tried in order when the WinBridge handler is absent");

#define WB_MAX_RUNNERS 8
/* Parsed once at init (the params are read-only): runners[0] may be WinBridge. */
static char *wine_list;
static const char *runners[WB_MAX_RUNNERS];
static int n_runners, first_wine;

/*
 * Open the first of runners[0..n) the caller can execute, resolved like execve()
 * in the caller's root and mount namespace. open_exec() applies every check the
 * exec would (regular file, MAY_EXEC, noexec mount), so a runner that exists but
 * cannot run is skipped instead of failing the exec with EACCES.
 */
static struct file *open_runner(int n, int *idx)
{
	int i;

	for (i = 0; i < n; i++) {
		struct file *file = open_exec(runners[i]);

		if (!IS_ERR(file)) {
			*idx = i;
			return file;
		}
	}
	return NULL;
}

/* Release an open_exec() file that did not become bprm->interpreter (fs/exec.c do_close_execat()). */
static void put_runner(struct file *file)
{
	/*
	 * Undo exactly what open_exec() did; checked against fs/exec.c of each tree.
	 * exe_file_*() came with FMODE_FSNOTIFY_HSM in v6.14 and in the 5.10.y,
	 * 5.15.y, 6.1.y and 6.12.105+ stable backports (6.6.y has the helper but no
	 * HSM, so plain allow_write_access() is the same there). v6.11..v6.11.10
	 * and v6.12..v6.12.1 took no write denial at all (commit 2a010c412853,
	 * reverted in 6.11.11, 6.12.2 and 6.13): allowing there would raise
	 * i_writecount for good.
	 */
#if defined(FMODE_FSNOTIFY_HSM)
	exe_file_allow_write_access(file);
#elif (LINUX_VERSION_CODE >= KERNEL_VERSION(6, 11, 0) && \
       LINUX_VERSION_CODE < KERNEL_VERSION(6, 11, 11)) || \
      (LINUX_VERSION_CODE >= KERNEL_VERSION(6, 12, 0) && \
       LINUX_VERSION_CODE < KERNEL_VERSION(6, 12, 2))
	/* nothing to undo */
#else
	allow_write_access(file);
#endif
	fput(file);
}

static int load_winbridge(struct linux_binprm *bprm)
{
	unsigned char nt[WB_NT_HDR_SIZE];
	loff_t size = i_size_read(file_inode(bprm->file));
	/* bprm->buf is zero-padded past EOF; classify only real file bytes. */
	size_t len = clamp_t(loff_t, size, 0, sizeof(bprm->buf));
	size_t need = wb_pe_need(bprm->buf, len);
	enum wb_kind kind;
	struct file *file;
	const char *run;
	bool is_wine;
	int retval, r;

	if (need > len && (loff_t)need <= size) {
		/* NT headers lie beyond bprm->buf: read just those bytes. */
		loff_t pos = need - WB_NT_HDR_SIZE;
		ssize_t n = kernel_read(bprm->file, nt, sizeof(nt), &pos);

		/* A read failure means "not recognised", not a failed exec. */
		kind = n > 0 ? wb_classify_nt(nt, n) : WB_NONE;
	} else {
		kind = wb_classify(bprm->buf, len, bprm->interp);
	}
	if (kind == WB_NONE)
		return -ENOEXEC;

	/*
	 * The interpreter has to be able to open the program by path. Checked before
	 * a runner is opened, as binfmt_misc does, so the common failure never needs
	 * put_runner() (whose write-access rules vary between kernel builds).
	 */
	if (bprm->interp_flags & BINPRM_FLAGS_PATH_INACCESSIBLE)
		return -ENOENT;

	/*
	 * Opened before bprm is modified, so -ENOEXEC still lets the next handler
	 * try. DLLs only go to WinBridge: plain Wine cannot run them.
	 */
	file = open_runner(kind == WB_DLL ? first_wine : n_runners, &r);
	if (!file)
		return -ENOEXEC;
	run = runners[r];
	is_wine = r >= first_wine;

	pr_debug("%s: kind %d -> %s\n", bprm->interp, kind, run);

	/* argv is built back to front: drop argv[0], push path, [msiexec /i,] runner. */
	retval = remove_arg_zero(bprm);
	if (retval)
		goto out;
	retval = copy_string_kernel(bprm->interp, bprm);
	if (retval < 0)
		goto out;
	bprm->argc++;
	if (is_wine && kind == WB_MSI) {
		retval = copy_string_kernel("/i", bprm);
		if (retval < 0)
			goto out;
		bprm->argc++;
		retval = copy_string_kernel("msiexec", bprm);
		if (retval < 0)
			goto out;
		bprm->argc++;
	}
	retval = copy_string_kernel(run, bprm);
	if (retval < 0)
		goto out;
	bprm->argc++;
	retval = bprm_change_interp(run, bprm);
	if (retval < 0)
		goto out;

	/*
	 * No have_execfd / execfd_creds: credentials come from the
	 * interpreter, so a setuid PE file gains nothing.
	 */
	bprm->interpreter = file;
	return 0;
out:
	/* free_bprm() does not release bprm->interpreter, so it is never set on failure. */
	put_runner(file);
	return retval;
}

static struct linux_binfmt winbridge_format = {
	.module		= THIS_MODULE,
	.load_binary	= load_winbridge,
};

static int add_runner(const char *path)
{
	if (path[0] != '/') {
		pr_err("runner path '%s' is not absolute\n", path);
		return -EINVAL;
	}
	if (strnlen(path, PATH_MAX) >= PATH_MAX) {
		pr_err("runner path too long\n");
		return -ENAMETOOLONG;
	}
	if (n_runners == WB_MAX_RUNNERS) {
		pr_err("more than %d runners\n", WB_MAX_RUNNERS);
		return -E2BIG;
	}
	runners[n_runners++] = path;
	return 0;
}

static int __init winbridge_binfmt_init(void)
{
	char *rest, *tok;
	int ret;

	if (interpreter && interpreter[0]) {
		ret = add_runner(interpreter);
		if (ret)
			return ret;
	}
	first_wine = n_runners;
	wine_list = kstrdup(wine ? wine : "", GFP_KERNEL);
	if (!wine_list)
		return -ENOMEM;
	rest = wine_list;
	while ((tok = strsep(&rest, ":"))) {
		if (!*tok)
			continue;
		ret = add_runner(tok);
		if (ret) {
			kfree(wine_list);
			return ret;
		}
	}
	/* Head of the list: consulted before binfmt_misc. */
	insert_binfmt(&winbridge_format);
	pr_info("loaded, %d runner(s), first %s\n", n_runners, n_runners ? runners[0] : "(none)");
	return 0;
}

static void __exit winbridge_binfmt_exit(void)
{
	unregister_binfmt(&winbridge_format);
	kfree(wine_list);
	pr_info("unloaded\n");
}

module_init(winbridge_binfmt_init);
module_exit(winbridge_binfmt_exit);

MODULE_LICENSE("GPL");
MODULE_AUTHOR("WinBridge Developer");
MODULE_DESCRIPTION("Run Windows PE/MSI programs through WinBridge or Wine at exec time");
MODULE_VERSION("0.10.0");
