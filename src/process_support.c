// Runs a shell command with a pipe to its stdin or stdout, for IO.popen.
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

// Starts `/bin/sh -c command` and returns the parent's end of a pipe to its
// stdout (mode "r") or stdin (otherwise), or null with errno set.
FILE *nat_popen2(const char *command, const char *mode, int merge_stderr, pid_t *pid) {
    int fd[2];
    if (pipe(fd) != 0)
        return NULL;
    const int read_end = 0;
    const int write_end = 1;
    const int is_read = strcmp(mode, "r") == 0;

    pid_t child = fork();
    if (child == -1) {
        int error = errno;
        close(fd[read_end]);
        close(fd[write_end]);
        errno = error;
        return NULL;
    }

    if (child == 0) {
        if (is_read) {
            close(fd[read_end]);
            dup2(fd[write_end], STDOUT_FILENO);
        } else {
            close(fd[write_end]);
            dup2(fd[read_end], STDIN_FILENO);
        }
        if (merge_stderr && dup2(STDOUT_FILENO, STDERR_FILENO) == -1)
            _exit(127);
        // A process group of its own lets a negative PID signal the shell's
        // children too.
        setpgid(0, 0);
        execl("/bin/sh", "/bin/sh", "-c", command, (char *)NULL);
        _exit(127);
    }

    *pid = child;
    if (is_read) {
        close(fd[write_end]);
        return fdopen(fd[read_end], "r");
    }
    close(fd[read_end]);
    return fdopen(fd[write_end], "w");
}

// Closes the pipe and waits for the command, returning its wait status, or
// -1 when it can't be collected.
int nat_pclose2(FILE *file, pid_t pid) {
    int status;
    fclose(file);
    while (waitpid(pid, &status, 0) == -1) {
        if (errno != EINTR)
            return -1;
    }
    return status;
}

// Polls a child for Process.detach. A missing or already reaped child is
// reported as a successful poll with *waited == -1.
int nat_waitpid_nohang(pid_t pid, pid_t *waited, int *status) {
    do {
        *waited = waitpid(pid, status, WNOHANG);
    } while (*waited == -1 && errno == EINTR);
    if (*waited == -1 && errno != ECHILD)
        return errno;
    return 0;
}
