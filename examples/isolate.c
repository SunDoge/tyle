// Build instructions in docs/aot.md. Enable optional POSIX worker groups.
#define TY_NO_MAIN
#define TY_PTHREADS
#include "update.c"

static void *produce(void *unused) {
    (void)unused;
    TyIsolate *worker = ty_isolate_new();
    TyMessage *msg = NULL;
    if (worker) ty_send(worker, 0, 18, &msg);
    ty_isolate_drop(worker);
    return msg;
}

int main(void) {
    int64_t inputs[128], outputs[128];
    for (int i = 0; i < 128; ++i) inputs[i] = i;
    if (ty_parallel_map(0, inputs, outputs, 128, 4)) return 1;
    for (int i = 0; i < 128; ++i) if (outputs[i] != i + 24) return 1;

    // Joining transfers the owned message. Its source heap no longer exists.
    pthread_t thread;
    void *msg = NULL;
    if (pthread_create(&thread, NULL, produce, NULL)) return 1;
    if (pthread_join(thread, &msg) || !msg) return 1;
    TyIsolate *ui = ty_isolate_new();
    if (!ui) {
        ty_message_drop(msg);
        return 1;
    }
    int64_t result;
    int rc = ty_receive(ui, msg, &result);
    if (!rc) printf("%" PRId64 "\n", result);
    else fprintf(stderr, "%s\n", ui->error);
    ty_isolate_drop(ui);
    return rc;
}
