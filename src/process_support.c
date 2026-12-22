// Platform support for subprocesses and their pipes.
#if defined(__linux__) && !defined(_GNU_SOURCE)
#define _GNU_SOURCE
#endif
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

#if defined(__linux__) || defined(__APPLE__)
static char *process_title;
static size_t title_capacity;
static size_t title_limit;
#endif

void nat_init_process_title(int argc, char **argv) {
#if defined(__linux__) || defined(__APPLE__)
    if (argc == 0 || !argv[0])
        return;

    // ps reads the original argument storage. Ruby gets independent copies
    // of the arguments before any user code can change the title.
    process_title = argv[0];
    int count = 0;
    while (count < argc && argv[count] == process_title + title_capacity)
        title_capacity += strlen(argv[count++]) + 1;

    // A compiled program may have a very short argv (e.g. "./app"). Like
    // MRI, move adjacent environment entries out of the way before threads
    // start. Only claim complete entries that fit in our bounded storage.
    static char saved_environment[4096];
    size_t used = 0;
    for (char **entry = environ; entry && *entry == process_title + title_capacity && title_capacity < 1024; ++entry) {
        size_t size = strlen(*entry) + 1;
        if (size > sizeof(saved_environment) - used)
            break;
        // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
        *entry = memcpy(saved_environment + used, *entry, size);
        used += size;
        title_capacity += size;
    }
    // macOS ps reads the original number of arguments. Leave a terminator
    // for each so it cannot interpret environment data as arguments.
    title_limit = title_capacity - count;
#endif
}

// Called under the runtime lock to serialize competing title changes.
void nat_set_process_title(const char *title) {
#if defined(__linux__) || defined(__APPLE__)
    if (!title_capacity)
        return;
    size_t length = strnlen(title, title_limit);
    // title_limit reserves space for the terminators within title_capacity.
    // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
    memcpy(process_title, title, length);
    // NOLINTNEXTLINE(clang-analyzer-security.insecureAPI.DeprecatedOrUnsafeBufferHandling)
    memset(process_title + length, 0, title_capacity - length);
#elif defined(__FreeBSD__) || defined(__OpenBSD__) || defined(__NetBSD__) || defined(__DragonFly__)
    setproctitle("%s", title);
#endif
}

static int spawn_pipe_command(pid_t *pid, const char *file, char *const argv[],
    int parent_end, int child_end, int target, int merge_stderr) {
    posix_spawn_file_actions_t actions;
    int error = posix_spawn_file_actions_init(&actions);
    if (error != 0)
        return error;

    error = posix_spawn_file_actions_addclose(&actions, parent_end);
    if (error == 0 && child_end != target)
        error = posix_spawn_file_actions_adddup2(&actions, child_end, target);
    if (error == 0 && child_end != target)
        error = posix_spawn_file_actions_addclose(&actions, child_end);
    if (error == 0 && merge_stderr)
        error = posix_spawn_file_actions_adddup2(&actions, STDOUT_FILENO, STDERR_FILENO);

    if (error == 0) {
        posix_spawnattr_t attributes;
        error = posix_spawnattr_init(&attributes);
        if (error == 0) {
            // A process group of its own lets a negative PID signal the
            // command and its children.
            error = posix_spawnattr_setflags(&attributes, POSIX_SPAWN_SETPGROUP);
            if (error == 0)
                error = posix_spawnattr_setpgroup(&attributes, 0);
            if (error == 0)
                error = posix_spawnp(pid, file, &actions, &attributes, argv, environ);
            posix_spawnattr_destroy(&attributes);
        }
    }

    posix_spawn_file_actions_destroy(&actions);
    return error;
}

// Starts the command and returns the parent's end of a pipe to its stdout
// (mode "r") or stdin (otherwise), or null with errno set.
FILE *nat_popen2(const char *file, char *const argv[], const char *mode, int merge_stderr, pid_t *pid) {
    int fd[2];
    if (pipe(fd) != 0)
        return NULL;

    int is_read = strcmp(mode, "r") == 0;
    int parent_end = fd[is_read ? 0 : 1];
    int child_end = fd[is_read ? 1 : 0];
    FILE *stream = fdopen(parent_end, is_read ? "r" : "w");
    if (stream == NULL) {
        int error = errno;
        close(parent_end);
        close(child_end);
        errno = error;
        return NULL;
    }

    int target = is_read ? STDOUT_FILENO : STDIN_FILENO;
    int error = spawn_pipe_command(pid, file, argv, parent_end, child_end, target, merge_stderr);
    close(child_end);
    if (error != 0) {
        fclose(stream);
        errno = error;
        return NULL;
    }
    return stream;
}

pid_t nat_waitpid(pid_t pid, int *status, int flags) {
    pid_t result;
    do {
        result = waitpid(pid, status, flags);
    } while (result == -1 && errno == EINTR);
    return result;
}

// Closes the pipe and waits for the command, returning its wait status, or
// -1 when it can't be collected.
int nat_pclose2(FILE *file, pid_t pid) {
    int status;
    fclose(file);
    return nat_waitpid(pid, &status, 0) == -1 ? -1 : status;
}

// Polls a child for Process.detach. A missing or already reaped child is
// reported as a successful poll with *waited == -1.
int nat_waitpid_nohang(pid_t pid, pid_t *waited, int *status) {
    *waited = nat_waitpid(pid, status, WNOHANG);
    if (*waited == -1 && errno != ECHILD)
        return errno;
    return 0;
}

struct spawn_redirect {
    int source;
    int destination;
};

struct spawn_file_action {
    const char *path;
    const int *descriptors;
    size_t count;
    int flags;
    unsigned int permissions;
};

// The child expects blocking standard streams. The flags belong to the
// open file descriptions, so clearing them through the parent's sources
// has the same effect as clearing them after dup2 in the child.
static void spawn_clear_nonblock(const struct spawn_redirect *redirects, size_t count,
    const struct spawn_file_action *files, size_t file_count) {
    int sources[] = { STDIN_FILENO, STDOUT_FILENO, STDERR_FILENO };
    for (size_t i = 0; i < count; i++) {
        if (redirects[i].destination <= STDERR_FILENO)
            sources[redirects[i].destination] = redirects[i].source;
    }
    for (size_t i = 0; i < file_count; i++) {
        for (size_t j = 0; j < files[i].count; j++) {
            int destination = files[i].descriptors[j];
            if (destination <= STDERR_FILENO)
                sources[destination] = -1;
        }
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

// posix_spawnp reports a single errno for both the directory action and the
// executable lookup. Check the directory only after spawning has failed.
int nat_spawn_directory_errno(const char *directory) {
    struct stat status;
    if (stat(directory, &status) != 0)
        return errno;
    if (!S_ISDIR(status.st_mode))
        return ENOTDIR;
    if (faccessat(AT_FDCWD, directory, X_OK, AT_EACCESS) != 0)
        return errno;
    return 0;
}

int nat_spawnp(pid_t *pid, const char *file, char *const argv[], char *const envp[],
    const char *directory, const struct spawn_redirect *redirects, size_t count,
    const struct spawn_file_action *files, size_t file_count) {
    if (count == 0 && file_count == 0 && directory == NULL) {
        spawn_clear_nonblock(redirects, count, files, file_count);
        return posix_spawnp(pid, file, NULL, NULL, argv, envp);
    }

    posix_spawn_file_actions_t actions;
    int error = posix_spawn_file_actions_init(&actions);
    if (error != 0)
        return error;

    if (directory != NULL) {
#if defined(__APPLE__) || defined(__linux__) || defined(__FreeBSD__)
        error = posix_spawn_file_actions_addchdir_np(&actions, directory);
#else
        error = ENOTSUP;
#endif
        if (error != 0) {
            posix_spawn_file_actions_destroy(&actions);
            return error;
        }
    }

    int *saved = count == 0 ? NULL : malloc(count * sizeof(*saved));
    if (count != 0 && saved == NULL) {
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

    // Open each file once in the child so a descriptor group shares its
    // offset and relative paths use the child's working directory.
    for (size_t i = 0; i < file_count && error == 0; i++) {
        const struct spawn_file_action *action = &files[i];
        int first = action->descriptors[0];
        error = posix_spawn_file_actions_addopen(&actions, first, action->path, action->flags, (mode_t)action->permissions);
        for (size_t j = 1; j < action->count && error == 0; j++)
            error = posix_spawn_file_actions_adddup2(&actions, first, action->descriptors[j]);
    }

    if (error == 0) {
        spawn_clear_nonblock(redirects, count, files, file_count);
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
