// Platform support for subprocesses and their pipes.
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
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

struct spawn_redirect {
    int source;
    int destination;
};

// The child expects blocking standard streams. The flags belong to the
// open file descriptions, so clearing them through the parent's sources
// has the same effect as clearing them after dup2 in the child.
static void spawn_clear_nonblock(const struct spawn_redirect *redirects, size_t count) {
    int sources[] = { STDIN_FILENO, STDOUT_FILENO, STDERR_FILENO };
    for (size_t i = 0; i < count; i++) {
        if (redirects[i].destination <= STDERR_FILENO)
            sources[redirects[i].destination] = redirects[i].source;
    }
    for (int stream = STDIN_FILENO; stream <= STDERR_FILENO; stream++) {
        int fd = sources[stream];
        if (fd == -1)
            continue;
        int flags = fcntl(fd, F_GETFL);
        if (flags != -1 && (flags & O_NONBLOCK))
            (void)fcntl(fd, F_SETFL, flags & ~O_NONBLOCK);
    }
}

int nat_spawnp(pid_t *pid, const char *file, char *const argv[], char *const envp[],
    const struct spawn_redirect *redirects, size_t count) {
    if (count == 0) {
        spawn_clear_nonblock(redirects, count);
        return posix_spawnp(pid, file, NULL, NULL, argv, envp);
    }

    posix_spawn_file_actions_t actions;
    int error = posix_spawn_file_actions_init(&actions);
    if (error != 0)
        return error;

    int *saved = malloc(count * sizeof(*saved));
    if (saved == NULL) {
        posix_spawn_file_actions_destroy(&actions);
        return ENOMEM;
    }

    // Keep temporary descriptors away from all the sources and destinations.
    int highest = STDERR_FILENO;
    for (size_t i = 0; i < count; i++) {
        saved[i] = -1;
        if (redirects[i].source > highest)
            highest = redirects[i].source;
        if (redirects[i].destination > highest)
            highest = redirects[i].destination;
    }

    for (size_t i = 0; i < count && error == 0; i++) {
        int source = redirects[i].source;
        int destination = redirects[i].destination;
        if (source == -1) {
            error = posix_spawn_file_actions_addclose(&actions, destination);
            continue;
        }
        // Save a source before an earlier action can replace or close it.
        // A distinct source also clears CLOEXEC for an identity redirect.
        int save_source = source == destination;
        for (size_t earlier = 0; !save_source && earlier < i; earlier++) {
            if (redirects[earlier].destination == source && redirects[earlier].source != source)
                save_source = 1;
        }
        if (save_source) {
            if (highest == INT_MAX) {
                error = EBADF;
                break;
            }
            saved[i] = fcntl(source, F_DUPFD_CLOEXEC, highest + 1);
            if (saved[i] == -1) {
                error = errno;
                break;
            }
            source = saved[i];
        }
        if (error == 0)
            error = posix_spawn_file_actions_adddup2(&actions, source, destination);
    }

    if (error == 0) {
        spawn_clear_nonblock(redirects, count);
        error = posix_spawnp(pid, file, &actions, NULL, argv, envp);
    }
    posix_spawn_file_actions_destroy(&actions);
    for (size_t i = 0; i < count; i++) {
        if (saved[i] != -1)
            close(saved[i]);
    }
    free(saved);
    return error;
}
