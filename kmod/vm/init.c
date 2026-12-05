/*
 * PID 1 of the WinBridge binfmt test VM.
 *
 * Exercises winbridge_binfmt.ko inside a throwaway QEMU guest and prints one
 * "WBTEST ok|FAIL <name>" line per check, then "WBTEST RESULT PASS|FAIL",
 * and powers the VM off. If /winbridge_binfmt.ko is absent from the
 * initramfs, only the module-independent checks run (run.sh --no-module).
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <unistd.h>

#define KO_PATH "/winbridge_binfmt.ko"
#define INTERP "/fakeinterp"
#define FAKEWINE "/fakewine"
#define NX_WINE "/nx/fakewine"	/* on a noexec mount: listed before FAKEWINE, must be skipped */
#define LOAD_PARAMS "interpreter=" INTERP " wine=/nowine:" NX_WINE "::" FAKEWINE ":"
#define PARAM_PATH "/sys/module/winbridge_binfmt/parameters/interpreter"
#define NOBODY 65534
#define FAKE_EXIT 42
#define FAR_LFANEW 0x1000	/* e_lfanew of /t/far.exe, far past BINPRM_BUF_SIZE */

static int failures;

static void ok(const char *name)
{
	printf("WBTEST ok %s\n", name);
}

static void fail(const char *name, const char *fmt, ...)
{
	va_list ap;

	failures++;
	printf("WBTEST FAIL %s: ", name);
	va_start(ap, fmt);
	vprintf(fmt, ap);
	va_end(ap);
	printf("\n");
}

static void die(const char *what)
{
	printf("WBTEST FAIL setup: %s: %s\nWBTEST RESULT FAIL\n", what, strerror(errno));
	sync();
	reboot(RB_POWER_OFF);
	_exit(1);
}

/* ---------- test file creation ---------- */

static unsigned char *slurp(const char *path, size_t *len)
{
	int fd = open(path, O_RDONLY | O_CLOEXEC);
	struct stat st;
	unsigned char *buf;

	if (fd < 0 || fstat(fd, &st) < 0)
		die(path);
	buf = malloc(st.st_size);
	if (!buf || read(fd, buf, st.st_size) != st.st_size)
		die(path);
	close(fd);
	*len = st.st_size;
	return buf;
}

static void spit(const char *path, const void *buf, size_t len, mode_t mode)
{
	int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);

	if (fd < 0 || write(fd, buf, len) != (ssize_t)len || fchmod(fd, mode) < 0)
		die(path);
	close(fd);
}

static void copy(const char *src, const char *dst, size_t maxlen)
{
	size_t len;
	unsigned char *buf = slurp(src, &len);

	spit(dst, buf, len < maxlen ? len : maxlen, 0755);
	free(buf);
}

static unsigned int lfanew(const char *path)
{
	size_t len;
	unsigned char *buf = slurp(path, &len);
	unsigned int off;

	if (len < 0x40 || buf[0] != 'M' || buf[1] != 'Z')
		die("sample is not MZ");
	off = buf[0x3c] | buf[0x3d] << 8 | buf[0x3e] << 16 | (unsigned)buf[0x3f] << 24;
	free(buf);
	return off;
}

static void make_files(void)
{
	static const unsigned char ole[8] = { 0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1 };
	unsigned char msi[512] = { 0 }, stub[128] = { 0 }, far[FAR_LFANEW + 512] = { 0 };
	const char *x64 = "/samples/x64.exe";
	unsigned int pe = lfanew(x64);
	size_t len;
	unsigned char *buf;

	copy(x64, "/t/x64.exe", (size_t)-1);
	copy(x64, "/t/suid.exe", (size_t)-1);
	copy("/samples/x64.dll", "/t/x64.dll", (size_t)-1);
	copy("/samples/i386.exe", "/t/i386.exe", (size_t)-1);
	copy("/samples/native.dll", "/t/native.dll", (size_t)-1);
	copy(INTERP, "/t/elf", (size_t)-1);
	copy(INTERP, FAKEWINE, (size_t)-1);
	copy(INTERP, "/t/suid-elf", (size_t)-1);

	memcpy(msi, ole, sizeof(ole));
	spit("/t/x.msi", msi, sizeof(msi), 0755);
	spit("/t/UPPER.MSI", msi, sizeof(msi), 0755);
	spit("/t/x.doc", msi, sizeof(msi), 0755);

	/* DOS-only MZ: e_lfanew points at text, not at "PE\0\0" */
	stub[0] = 'M';
	stub[1] = 'Z';
	stub[0x3c] = 0x40;
	memcpy(stub + 0x40, "This program cannot be run in DOS mode.\r\n$", 42);
	spit("/t/dos-stub.exe", stub, sizeof(stub), 0755);

	/* truncated PEs: inside the signature, and inside the optional header */
	copy(x64, "/t/trunc-sig.exe", pe + 2);
	copy(x64, "/t/trunc-opt.exe", pe + 24 + 16);

	buf = slurp(x64, &len);

	/* NT headers moved past bprm->buf (e_lfanew 0x1000): the module has to kernel_read() them */
	if (len < pe + sizeof(far) - FAR_LFANEW)
		die("sample too small for far.exe");
	memcpy(far, buf, 0x40);
	far[0x3c] = FAR_LFANEW & 0xff;
	far[0x3d] = FAR_LFANEW >> 8;
	memcpy(far + FAR_LFANEW, buf + pe, sizeof(far) - FAR_LFANEW);
	spit("/t/far.exe", far, sizeof(far), 0755);
	spit("/t/far-trunc.exe", far, FAR_LFANEW + 24 + 16, 0755);

	/* valid PE with machine patched to ARM64 (0xAA64) */
	buf[pe + 4] = 0x64;
	buf[pe + 5] = 0xAA;
	spit("/t/arm64.exe", buf, len, 0755);
	free(buf);

	spit("/t/script", "#!/fakeinterp-sh\n", 17, 0755);
	spit("/t/pe-script", "#!/t/x64.exe\n", 13, 0755);

	copy(x64, "/nx/x64.exe", (size_t)-1);
	copy(INTERP, NX_WINE, (size_t)-1);
	copy(x64, "/t/unreadable.exe", (size_t)-1);
	if (chmod("/t/unreadable.exe", 0711) || symlink("x64.exe", "/t/link.exe") ||
	    symlink("x.doc", "/t/link.msi") || symlink("x.msi", "/t/link-noext"))
		die("unreadable/symlink copies");

	if (chown("/t/suid-elf", 0, 0) || chmod("/t/suid-elf", 06755) ||
	    chown("/t/suid.exe", 0, 0) || chmod("/t/suid.exe", 06755))
		die("chown setuid copies");
}

/* ---------- running a program ---------- */

struct run {
	int exec_err;	/* errno from execve, 0 if exec succeeded */
	int status;	/* waitpid status */
	char out[8192];
};

static char *const test_argv[] = { "argv0-ignored", "a1", "a 2", NULL };
static char *const test_envp[] = { "PATH=/", "WBTEST=1", NULL };

/* path != NULL: execve(path); else execveat(fd, "", AT_EMPTY_PATH). uid != 0: drop to uid first. */
static void run(const char *path, int fd, uid_t uid, struct run *r)
{
	int outp[2], errp[2];
	size_t got = 0;
	ssize_t n;
	pid_t pid;

	memset(r, 0, sizeof(*r));
	if (pipe2(outp, O_CLOEXEC) < 0 || pipe2(errp, O_CLOEXEC) < 0)
		die("pipe2");
	fflush(stdout);
	pid = fork();
	if (pid < 0)
		die("fork");
	if (pid == 0) {
		int e;

		alarm(60);
		if (uid && (setgroups(0, NULL) || setgid(uid) || setuid(uid))) {
			e = errno;
			goto out;
		}
		dup2(outp[1], 1);
		dup2(outp[1], 2);
		if (path)
			execve(path, test_argv, test_envp);
		else
			syscall(SYS_execveat, fd, "", test_argv, test_envp, AT_EMPTY_PATH);
		e = errno;
out:
		if (write(errp[1], &e, sizeof(e)) < 0)
			_exit(126);
		_exit(127);
	}
	close(outp[1]);
	close(errp[1]);
	if (read(errp[0], &r->exec_err, sizeof(r->exec_err)) != sizeof(r->exec_err))
		r->exec_err = 0;
	while (got < sizeof(r->out) - 1 && (n = read(outp[0], r->out + got, sizeof(r->out) - 1 - got)) > 0)
		got += n;
	r->out[got] = 0;
	close(outp[0]);
	close(errp[0]);
	waitpid(pid, &r->status, 0);
}

static const char *describe(const struct run *r)
{
	static char d[9000];

	if (r->exec_err)
		snprintf(d, sizeof(d), "exec failed errno %d (%s)", r->exec_err, strerror(r->exec_err));
	else if (WIFSIGNALED(r->status))
		snprintf(d, sizeof(d), "killed by signal %d; output: [%s]", WTERMSIG(r->status), r->out);
	else
		snprintf(d, sizeof(d), "exit %d; output: [%s]", WEXITSTATUS(r->status), r->out);
	for (char *p = d; *p; p++)
		if (*p == '\n')
			*p = '|';
	return d;
}

/* Exec succeeded, fakeinterp exited 42 and printed exactly this argv. */
static int ran_with(const struct run *r, const char *const *argv)
{
	char exp[4096];
	size_t len = 0;
	int argc = 0;

	while (argv[argc])
		argc++;
	len += snprintf(exp + len, sizeof(exp) - len, "argc=%d\n", argc);
	for (int i = 0; i < argc; i++)
		len += snprintf(exp + len, sizeof(exp) - len, "argv[%d]=%s\n", i, argv[i]);
	return !r->exec_err && WIFEXITED(r->status) && WEXITSTATUS(r->status) == FAKE_EXIT &&
	       strncmp(r->out, exp, len) == 0 && strncmp(r->out + len, "euid=", 5) == 0;
}

static void expect_errno(const char *name, const char *path, int want)
{
	struct run r;

	run(path, -1, 0, &r);
	if (r.exec_err == want)
		ok(name);
	else
		fail(name, "want errno %d (%s), got %s", want, strerror(want), describe(&r));
}

static void expect_argv(const char *name, const char *path, const char *const *want)
{
	struct run r;

	run(path, -1, 0, &r);
	if (ran_with(&r, want))
		ok(name);
	else
		fail(name, "want argv[0]=%s argv[1]=%s ..., got %s", want[0], want[1], describe(&r));
}

static void expect_interp(const char *name, const char *path)
{
	const char *want[] = { INTERP, path, "a1", "a 2", NULL };

	expect_argv(name, path, want);
}

/* Pass/fail line for a check whose name gets a phase suffix. */
static void report(int good, const char *base, const char *suffix, const char *detail)
{
	char name[64];

	snprintf(name, sizeof(name), "%s-%s", base, suffix);
	if (good)
		ok(name);
	else
		fail(name, "%s", detail);
}

/* Module-independent checks: the ELF and script paths must keep working. */
static void unaffected_checks(const char *suffix)
{
	const char *elf[] = { "argv0-ignored", "a1", "a 2", NULL };
	const char *script[] = { "/fakeinterp-sh", "/t/script", "a1", "a 2", NULL };
	unsigned int euid = 1;
	struct run r;
	char *p;

	run("/t/elf", -1, 0, &r);
	report(ran_with(&r, elf), "elf-unaffected", suffix, describe(&r));

	run("/t/script", -1, 0, &r);
	report(ran_with(&r, script), "script-unaffected", suffix, describe(&r));

	/* control for the setuid PE test: a setuid-root ELF does elevate here (no nosuid) */
	run("/t/suid-elf", -1, NOBODY, &r);
	p = strstr(r.out, "euid=");
	report(!r.exec_err && p && sscanf(p, "euid=%u", &euid) == 1 && euid == 0,
	       "setuid-elf-control", suffix, describe(&r));
}

static void all_enoexec(const char *suffix)
{
	static const char *files[] = { "/t/x64.exe", "/t/x64.dll", "/t/i386.exe", "/t/x.msi",
				       "/t/UPPER.MSI", "/t/x.doc", "/t/dos-stub.exe", "/t/trunc-sig.exe",
				       "/t/trunc-opt.exe", "/t/native.dll", "/t/arm64.exe", "/t/far.exe",
				       "/t/far-trunc.exe", NULL };
	char name[128];

	for (int i = 0; files[i]; i++) {
		snprintf(name, sizeof(name), "%s-%s", strrchr(files[i], '/') + 1, suffix);
		expect_errno(name, files[i], ENOEXEC);
	}
}

/* ---------- module checks ---------- */

static int load_module(void)
{
	char buf[256] = { 0 };
	int fd = open(KO_PATH, O_RDONLY | O_CLOEXEC), pfd;
	ssize_t n;

	if (fd < 0 || syscall(SYS_finit_module, fd, LOAD_PARAMS, 0) != 0) {
		fail("load", "finit_module: %s", strerror(errno));
		return -1;
	}
	close(fd);
	ok("load");

	pfd = open(PARAM_PATH, O_RDONLY | O_CLOEXEC);
	n = pfd < 0 ? -1 : read(pfd, buf, sizeof(buf) - 1);
	if (n > 0 && strcmp(buf, INTERP "\n") == 0)
		ok("param-interpreter");
	else
		fail("param-interpreter", "%s: [%s] %s", PARAM_PATH, n > 0 ? buf : "",
		     n > 0 ? "" : strerror(errno));
	if (pfd >= 0)
		close(pfd);
	return 0;
}

static void setuid_pe(void)
{
	const char *want[] = { INTERP, "/t/suid.exe", "a1", "a 2", NULL };
	unsigned int euid = 0, egid = 0;
	struct run r;
	char *p;

	run("/t/suid.exe", -1, NOBODY, &r);
	p = strstr(r.out, "euid=");
	if (ran_with(&r, want) && p && sscanf(p, "euid=%u egid=%u", &euid, &egid) == 2 &&
	    euid == NOBODY && egid == NOBODY)
		ok("setuid-pe-no-elevation");
	else
		fail("setuid-pe-no-elevation", "want euid=egid=%d, got %s", NOBODY, describe(&r));
}

static void execveat_checks(void)
{
	char fdpath[32];
	struct run r;
	int fd;

	fd = open("/t/x64.exe", O_RDONLY | O_CLOEXEC);
	if (fd < 0)
		die("open x64.exe");
	run(NULL, fd, 0, &r);
	close(fd);
	if (r.exec_err == ENOENT)
		ok("execveat-cloexec-enoent");
	else
		fail("execveat-cloexec-enoent", "want ENOENT, got %s", describe(&r));
	/* that failure path opened the runner and must have released it (else ETXTBSY) */
	fd = open(INTERP, O_WRONLY | O_CLOEXEC);
	if (fd >= 0)
		ok("runner-released-after-enoent");
	else
		fail("runner-released-after-enoent", "open %s for writing: %s", INTERP, strerror(errno));
	if (fd >= 0)
		close(fd);
	/* ...and released only once: a raised i_writecount makes exec of the runner fail with ETXTBSY */
	{
		const char *want[] = { "argv0-ignored", "a1", "a 2", NULL };

		expect_argv("runner-execs-after-enoent", INTERP, want);
	}

	fd = open("/t/x64.exe", O_RDONLY);
	if (fd < 0)
		die("open x64.exe");
	snprintf(fdpath, sizeof(fdpath), "/dev/fd/%d", fd);
	{
		const char *want[] = { INTERP, fdpath, "a1", "a 2", NULL };

		run(NULL, fd, 0, &r);
		if (ran_with(&r, want))
			ok("execveat-fd-runs");
		else
			fail("execveat-fd-runs", "want argv[1]=%s, got %s", fdpath, describe(&r));
	}
	close(fd);
}

/* How paths reach the runner: argv[1] is the path as passed to execve (bprm->interp). */
static void path_checks(void)
{
	const char *rel[] = { INTERP, "./x64.exe", "a1", "a 2", NULL };
	const char *script[] = { INTERP, "/t/x64.exe", "/t/pe-script", "a1", "a 2", NULL };
	const char *unreadable[] = { INTERP, "/t/unreadable.exe", "a1", "a 2", NULL };
	struct run r;

	if (chdir("/t"))
		die("chdir /t");
	expect_argv("relative-path", "./x64.exe", rel);
	if (chdir("/"))
		die("chdir /");
	expect_interp("symlink-pe", "/t/link.exe");
	/* the .msi test uses the name that was exec'd, not the symlink target */
	expect_interp("symlink-named-msi-to-ole-doc", "/t/link.msi");
	expect_errno("symlink-unnamed-to-msi-enoexec", "/t/link-noext", ENOEXEC);
	expect_argv("script-interpreter-is-pe", "/t/pe-script", script);

	/* 0711: exec works, the runner then cannot read the program (as for a 0711 script) */
	run("/t/unreadable.exe", -1, NOBODY, &r);
	if (ran_with(&r, unreadable) && strstr(r.out, "argv1-open=Permission denied"))
		ok("unreadable-0711-dispatched-runner-gets-eacces");
	else
		fail("unreadable-0711-dispatched-runner-gets-eacces", "got %s", describe(&r));
}

/* Without WinBridge the module falls back to Wine (/nowine absent, then /fakewine); without both, -ENOEXEC. */
static void wine_fallback(void)
{
	const char *exe[] = { FAKEWINE, "/t/x64.exe", "a1", "a 2", NULL };
	const char *i386[] = { FAKEWINE, "/t/i386.exe", "a1", "a 2", NULL };
	const char *msi[] = { FAKEWINE, "msiexec", "/i", "/t/x.msi", "a1", "a 2", NULL };

	/* a runner that exists but cannot be executed is skipped, not an EACCES for every PE */
	if (chmod(INTERP, 0644))
		die("chmod interp");
	expect_argv("interp-not-executable-skipped", "/t/x64.exe", exe);
	if (chmod(INTERP, 0755))
		die("chmod interp back");

	if (rename(INTERP, INTERP ".away"))
		die("rename interp");
	if (mkdir(INTERP, 0755))
		die("mkdir interp");
	expect_argv("interp-directory-skipped", "/t/x64.exe", exe);
	if (rmdir(INTERP))
		die("rmdir interp");
	/* every Wine check below also proves NX_WINE (noexec mount) is skipped */
	expect_argv("wine-exe-x64", "/t/x64.exe", exe);
	expect_argv("wine-exe-i386", "/t/i386.exe", i386);
	expect_argv("wine-msi-msiexec", "/t/x.msi", msi);
	expect_errno("wine-dll-enoexec", "/t/x64.dll", ENOEXEC);
	expect_errno("wine-doc-enoexec", "/t/x.doc", ENOEXEC);
	if (rename(FAKEWINE, FAKEWINE ".away"))
		die("rename fakewine");
	expect_errno("no-runner-exe-enoexec", "/t/x64.exe", ENOEXEC);
	expect_errno("no-runner-msi-enoexec", "/t/x.msi", ENOEXEC);
	if (rename(FAKEWINE ".away", FAKEWINE) || rename(INTERP ".away", INTERP))
		die("restore runners");
	expect_interp("interp-restored", "/t/x64.exe");
}

static void unload_module(void)
{
	struct stat st;

	if (syscall(SYS_delete_module, "winbridge_binfmt", O_NONBLOCK) == 0)
		ok("unload");
	else
		fail("unload", "delete_module: %s", strerror(errno));
	if (stat("/sys/module/winbridge_binfmt", &st) < 0 && errno == ENOENT)
		ok("unload-sysfs-gone");
	else
		fail("unload-sysfs-gone", "/sys/module/winbridge_binfmt still present");
	expect_errno("x64.exe-after-unload", "/t/x64.exe", ENOEXEC);
	expect_errno("x.msi-after-unload", "/t/x.msi", ENOEXEC);
}

/* finit_module with @params; returns 0 or errno. */
static int load_with(const char *params)
{
	int fd = open(KO_PATH, O_RDONLY | O_CLOEXEC), ret = 0;

	if (fd < 0)
		die("open ko");
	if (syscall(SYS_finit_module, fd, params, 0) != 0)
		ret = errno;
	close(fd);
	return ret;
}

static void expect_load(const char *name, const char *params, int want)
{
	int got = load_with(params);

	if (got == want)
		ok(name);
	else
		fail(name, "want %d (%s), got %d (%s)", want, strerror(want), got, strerror(got));
}

/* Parameter parsing, after the main run unloaded the module. */
static void param_checks(void)
{
	const char *exe[] = { FAKEWINE, "/t/x64.exe", "a1", "a 2", NULL };

	expect_load("param-9-runners-e2big", "interpreter=/a wine=/b:/c:/d:/e:/f:/g:/h:/i", E2BIG);
	expect_load("param-8-runners-ok", "interpreter=/a wine=/b:/c:/d:/e:/f:/g:" FAKEWINE, 0);
	expect_argv("param-8-runners-last-used", "/t/x64.exe", exe);
	if (syscall(SYS_delete_module, "winbridge_binfmt", O_NONBLOCK))
		fail("param-8-runners-unload", "%s", strerror(errno));
	expect_load("param-relative-einval", "wine=/usr/bin/wine:wine", EINVAL);
	expect_load("param-empty-interpreter", "interpreter= wine=" FAKEWINE, 0);
	expect_argv("empty-interpreter-exe-to-wine", "/t/x64.exe", exe);
	expect_errno("empty-interpreter-dll-enoexec", "/t/x64.dll", ENOEXEC);
	if (syscall(SYS_delete_module, "winbridge_binfmt", O_NONBLOCK) == 0)
		ok("param-empty-interpreter-unload");
	else
		fail("param-empty-interpreter-unload", "%s", strerror(errno));
}

/* Scan the whole kernel log for splats; echo module-related lines for the record. */
static void dmesg_check(void)
{
	static const char *bad[] = { "WARNING:", "BUG:", "Oops", "general protection fault",
				     "Call Trace:", "Kernel panic", NULL };
	char rec[8192];
	int fd = open("/dev/kmsg", O_RDONLY | O_NONBLOCK | O_CLOEXEC), hits = 0;
	ssize_t n;

	if (fd < 0) {
		fail("dmesg-clean", "open /dev/kmsg: %s", strerror(errno));
		return;
	}
	for (;;) {
		n = read(fd, rec, sizeof(rec) - 1);
		if (n < 0 && errno == EPIPE)
			continue;	/* record overwritten in the ring buffer */
		if (n <= 0)
			break;
		rec[n] = 0;
		char *msg = strchr(rec, ';');
		msg = msg ? msg + 1 : rec;
		msg[strcspn(msg, "\n")] = 0;
		if (strstr(msg, "winbridge"))
			printf("WBTEST info kmsg: %s\n", msg);
		for (int i = 0; bad[i]; i++)
			if (strstr(msg, bad[i])) {
				printf("WBTEST info kmsg-bad: %s\n", msg);
				hits++;
				break;
			}
	}
	close(fd);
	if (hits)
		fail("dmesg-clean", "%d WARNING/BUG/Oops line(s) in kernel log", hits);
	else
		ok("dmesg-clean");
}

int main(void)
{
	struct utsname u;
	struct stat st;
	int have_ko;
	int fd;

	if (mount("devtmpfs", "/dev", "devtmpfs", 0, NULL) && errno != EBUSY)
		die("mount /dev");
	fd = open("/dev/console", O_RDWR);
	if (fd >= 0) {
		dup2(fd, 0);
		dup2(fd, 1);
		dup2(fd, 2);
		if (fd > 2)
			close(fd);
	}
	setvbuf(stdout, NULL, _IONBF, 0);
	if (mount("proc", "/proc", "proc", 0, NULL))
		die("mount /proc");
	if (mount("sysfs", "/sys", "sysfs", 0, NULL))
		die("mount /sys");
	/* binfmt_misc deliberately NOT mounted: only the module may claim PE files */
	if (mount("tmpfs", "/t", "tmpfs", 0, "mode=0755"))
		die("mount /t");
	if (mkdir("/nx", 0755) || mount("tmpfs", "/nx", "tmpfs", MS_NOEXEC, "mode=0755"))
		die("mount /nx noexec");
	make_files();

	have_ko = stat(KO_PATH, &st) == 0;
	uname(&u);
	printf("WBTEST info kernel %s, mode %s\n", u.release, have_ko ? "module" : "no-module");

	all_enoexec("before-load");
	expect_errno("noexec-mount-pe-before-load", "/nx/x64.exe", EACCES);
	unaffected_checks("before-load");

	if (have_ko && load_module() == 0) {
		expect_interp("pe-exe-x64", "/t/x64.exe");
		expect_interp("pe-dll-x64", "/t/x64.dll");
		expect_interp("pe-exe-i386", "/t/i386.exe");
		expect_interp("pe-headers-past-buf", "/t/far.exe");
		expect_interp("msi", "/t/x.msi");
		expect_interp("msi-uppercase", "/t/UPPER.MSI");
		expect_errno("ole-doc-enoexec", "/t/x.doc", ENOEXEC);
		expect_errno("dos-stub-enoexec", "/t/dos-stub.exe", ENOEXEC);
		expect_errno("trunc-sig-enoexec", "/t/trunc-sig.exe", ENOEXEC);
		expect_errno("trunc-opt-enoexec", "/t/trunc-opt.exe", ENOEXEC);
		expect_errno("native-subsys-enoexec", "/t/native.dll", ENOEXEC);
		expect_errno("arm64-enoexec", "/t/arm64.exe", ENOEXEC);
		expect_errno("far-trunc-enoexec", "/t/far-trunc.exe", ENOEXEC);
		unaffected_checks("loaded");
		expect_errno("noexec-mount-pe-eacces", "/nx/x64.exe", EACCES);
		setuid_pe();
		execveat_checks();
		path_checks();
		wine_fallback();
		unload_module();
		param_checks();
	}

	dmesg_check();
	printf("WBTEST RESULT %s\n", failures ? "FAIL" : "PASS");
	sync();
	reboot(RB_POWER_OFF);
	return 0;
}
