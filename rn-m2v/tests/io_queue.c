#include "io_runtime.h"
#include "../plugin/io_queue.h"
#include <sched.h>

// No timing assumptions. Gates stop a read, GPU retirement or callback at a
// known point. alarm() turns a lock regression into a test failure.
typedef struct { pthread_mutex_t lock; pthread_cond_t cond; bool open; } gate;
#define GATE {PTHREAD_MUTEX_INITIALIZER, PTHREAD_COND_INITIALIZER, false}

static void signal_gate(gate *g) {
    pthread_mutex_lock(&g->lock);
    g->open = true;
    pthread_cond_broadcast(&g->cond);
    pthread_mutex_unlock(&g->lock);
}
static void wait_gate(gate *g) {
    pthread_mutex_lock(&g->lock);
    while (!g->open) pthread_cond_wait(&g->cond, &g->lock);
    pthread_mutex_unlock(&g->lock);
}
static void close_gate(gate *g) {
    pthread_mutex_destroy(&g->lock);
    pthread_cond_destroy(&g->cond);
}

typedef struct {
    pthread_t thread;
    void (*invoke)(void *);
    void *arg;
} task;
static task tasks[1024];
static size_t scheduled;
static pthread_mutex_t task_lock = PTHREAD_MUTEX_INITIALIZER;

static void *worker(void *ptr) {
    task *t = ptr;
    t->invoke(t->arg);
    return NULL;
}
static void schedule(void *executor, void (*invoke)(void *), void *arg) {
    assert(executor == tasks);
    pthread_mutex_lock(&task_lock);
    assert(scheduled < sizeof(tasks)/sizeof(tasks[0]));
    task *t = &tasks[scheduled++];
    *t = (task){.invoke=invoke, .arg=arg};
    assert(!pthread_create(&t->thread, NULL, worker, t));
    pthread_mutex_unlock(&task_lock);
}
static void join_workers(void) {
    // Call only once all committed jobs have reached their callbacks.
    for (size_t i = 0; i < scheduled; ++i) assert(!pthread_join(tasks[i].thread, NULL));
    scheduled = 0;
}

typedef struct {
    rn_io_queue queue;
    rn_io_upload uploads[RN_IO_LANES];
    rn_m2v_device device;
} queue;
static void create(queue *q, unsigned width, size_t limit) {
    memset(q, 0, sizeof(*q));
    assert(!rn_io_queue_init(&q->queue, width, limit, schedule, tasks));
    for (unsigned i = 0; i < width; ++i) rn_io_upload_init(&q->uploads[i], &q->device, 0);
}
static void destroy(queue *q) {
    assert(!q->queue.busy && !q->queue.head && !q->queue.tail && !q->queue.outstanding);
    for (unsigned i = 0; i < q->queue.width; ++i) rn_io_upload_destroy(&q->uploads[i]);
    io_released(&q->device);
    rn_io_queue_destroy(&q->queue);
}

typedef struct sample {
    rn_io_job job;
    queue *parent;
    rn_io_request op;
    rn_io_request *program;
    size_t count;
    rn_io_progress progress;
    rn_io_stats stats;
    gate *entered, *go, *handler, *resume, *retry;
    struct sample *follow;
    bool submit_follow;
    int result;
    atomic_int ran, notified, released;
    atomic_bool callback_done;
    uint8_t data[8];
} sample;

static int fd;
static bool writable(const void *p, size_t n) { return p && n; }
static void init(sample *s, queue *q, unsigned offset) {
    *s = (sample){.parent=q, .op={.kind=RN_IO_BYTES, .file={&q->device,fd,offset},
        .bytes=s->data, .size=sizeof(s->data)}};
    rn_io_job_init(&s->job, &q->queue);
}

static int work(void *owner, unsigned lane, const atomic_bool *cancel) {
    sample *s = owner;
    assert((s->ran++ == 0 || s->progress.prepared) && lane < s->parent->queue.width);
    if (s->retry && s->progress.prepared) signal_gate(s->retry);
    if (s->entered) signal_gate(s->entered);
    if (s->go) wait_gate(s->go);
    rn_io_reader r = {pread, writable, cancel, &s->stats};
    return rn_io_execute(&s->parent->uploads[lane], &r, s->program ? s->program : &s->op,
                         s->program ? s->count : 1, &s->progress);
}
static bool commit(sample *s);
static void notify(void *owner) {
    sample *s = owner;
    bool terminal;
    assert(s->notified++ == 0);
    s->result = rn_io_result(&s->job, &terminal);
    assert(terminal && rn_io_wait(&s->job) == s->result); // Reentrant wait.
    rn_io_cancel(&s->job);
    assert(!commit(s));
    if (s->handler) signal_gate(s->handler);
    if (s->resume) wait_gate(s->resume);
    if (s->follow) {
        if (s->submit_follow) assert(commit(s->follow));
        assert(!rn_io_wait(&s->follow->job));
    }
    atomic_store(&s->callback_done,true);
}
static void release_owner(void *owner) {
    sample *s = owner;
    assert(s->notified == 1 && s->released++ == 0);
}
static bool commit(sample *s) {
    return rn_io_commit(&s->job, s, work, notify, release_owner);
}
static void done(sample *s, int result) {
    assert(rn_io_wait(&s->job) == result);
    assert(s->notified == 1 && s->result == result);
}
static void pending(sample *s) {
    bool terminal;
    (void)rn_io_result(&s->job, &terminal);
    assert(!terminal && !s->notified && !s->released);
}

static void order(void) {
    queue a, b;
    create(&a, 1, 0);
    create(&b, 2, 0);
    sample x, y, independent;
    init(&x, &a, 0); init(&y, &a, 8); init(&independent, &b, 16);
    y.op.bytes = x.data;
    assert(rn_io_wait(&x.job) == EINVAL);
    rn_io_enqueue(&x.job);
    rn_io_enqueue(&x.job);
    rn_io_enqueue(&y.job);
    assert(commit(&y) && !commit(&y));
    assert(commit(&independent));
    done(&independent, 0);
    assert(!memcmp(independent.data, "QRSTUVWX", 8));
    pending(&y);
    assert(!y.ran && commit(&x));
    done(&x, 0); done(&y, 0);
    assert(!memcmp(x.data, "IJKLMNOP", 8));
    join_workers();
    assert(x.released && y.released && independent.released);
    destroy(&a); destroy(&b);
}

static void barriers(void) {
    queue q;
    create(&q, 2, 0);
    gate started = GATE, go = GATE;
    sample a, b, after, dropped, later;
    init(&a,&q,0); init(&b,&q,8); init(&dropped,&q,0); init(&after,&q,16); init(&later,&q,8);
    a.entered=&started; a.go=&go;
    assert(commit(&a)); wait_gate(&started);
    assert(commit(&b)); done(&b,0); // Another lane can run.
    rn_io_barrier(&q.queue);
    rn_io_enqueue(&dropped.job);
    assert(commit(&after));
    rn_io_abandon(&dropped.job);
    assert(!after.ran);
    rn_io_barrier(&q.queue);
    assert(commit(&later));
    pending(&after); pending(&later);
    signal_gate(&go);
    done(&a,0); done(&after,0); done(&later,0);
    assert(!dropped.ran && !dropped.notified);
    join_workers();
    close_gate(&started); close_gate(&go);
    destroy(&q);
}

static void rejection(void) {
    queue q;
    create(&q,1,1);
    sample first, full, cancelled, next;
    init(&first,&q,0); init(&full,&q,8); init(&cancelled,&q,16); init(&next,&q,0);
    rn_io_enqueue(&first.job);
    rn_io_enqueue(&full.job);
    assert(!rn_io_reject(&full.job,EFAULT));
    assert(commit(&full)); done(&full,EAGAIN);
    assert(!full.ran);
    assert(rn_io_reject(&first.job,EXDEV));
    assert(!rn_io_reject(&first.job,EIO));
    rn_io_cancel(&first.job);
    assert(commit(&first)); done(&first,EXDEV);
    assert(!first.ran);
    rn_io_cancel(&cancelled.job);
    assert(commit(&cancelled)); done(&cancelled,ECANCELED);
    assert(!cancelled.ran && !cancelled.stats.reads);
    assert(commit(&next)); done(&next,0);
    assert(!memcmp(next.data,"ABCDEFGH",8));
    join_workers();
    destroy(&q);
}

static void callbacks(void) {
    queue q, other;
    create(&q,1,1); create(&other,1,1);
    sample a, b, x, y;
    init(&a,&q,0); init(&b,&q,8);
    a.follow=&b; a.submit_follow=true;
    assert(commit(&a)); done(&a,0); done(&b,0);
    assert(!memcmp(b.data,"IJKLMNOP",8));
    // Neither handler can wait for the other's return indefinitely.
    gate gx = GATE, gy = GATE;
    init(&x,&q,0); init(&y,&other,8);
    x.handler=&gx; x.resume=&gy; x.follow=&y;
    y.handler=&gy; y.resume=&gx; y.follow=&x;
    assert(commit(&x) && commit(&y)); done(&x,0); done(&y,0);
    join_workers();
    assert(a.released && b.released && x.released && y.released);
    close_gate(&gx); close_gate(&gy);
    destroy(&q); destroy(&other);
}

static gate gpu_entered = GATE, gpu_go = GATE;
static void hold_upload(void) {
    signal_gate(&gpu_entered);
    wait_gate(&gpu_go);
}

static void cancellation(void) {
    queue q;
    create(&q,1,0);
    sample reading, waiting, copy;
    gate started = GATE, go = GATE;
    init(&reading,&q,0); init(&waiting,&q,8);
    reading.entered=&started; reading.go=&go;
    assert(commit(&reading)); wait_gate(&started);
    assert(commit(&waiting)); rn_io_cancel(&waiting.job); rn_io_cancel(&reading.job);
    pending(&reading); pending(&waiting);
    signal_gate(&go);
    done(&reading,ECANCELED); done(&waiting,ECANCELED);
    assert(!reading.stats.reads && !waiting.ran);
    close_gate(&started); close_gate(&go);

    init(&copy,&q,0);
    rn_m2v_buffer dst = {.device=&q.device, .data=copy.data, .length=8, .gpu_only=true};
    copy.op.kind=RN_IO_BUFFER;
    copy.op.target=(rn_io_resource){.device=&q.device, .storage=RN_IO_PRIVATE, .buffer=&dst, .length=8};
    q.device.on_wait = hold_upload;
    assert(commit(&copy)); wait_gate(&gpu_entered);
    rn_io_cancel(&copy.job); // Too late. The submission must retire before success.
    pending(&copy);
    assert(q.device.pending == 1 && !copy.data[0]);
    signal_gate(&gpu_go);
    done(&copy,0);
    assert(!memcmp(copy.data,"ABCDEFGH",8) && !q.device.pending);
    join_workers();
    close_gate(&gpu_entered); close_gate(&gpu_go);
    destroy(&q);
}

// Two distinct scratch buffers covering overlapping bytes. The first is
// unavailable until the delayed GPU read has completed. The allocator and
// release callbacks must both be able to acquire the queue lock.
typedef struct {
    rn_io_queue *queue;
    rn_m2v_buffer buffers[2];
    unsigned taken, returned;
} loan_test;

static int borrow_overlap(void *ptr, size_t minimum, rn_io_resource *out, void **held) {
    loan_test *test = ptr;
    assert(minimum == 8);
    pthread_mutex_lock(&test->queue->lock);
    rn_m2v_buffer *b = &test->buffers[test->taken++ != 0];
    pthread_mutex_unlock(&test->queue->lock);
    *out = (rn_io_resource){.device=b->device, .buffer=b, .length=b->length, .storage=RN_IO_SHARED};
    *held = test;
    return 0;
}
static void return_overlap(void *ptr) {
    loan_test *test = ptr;
    pthread_mutex_lock(&test->queue->lock);
    test->returned++;
    pthread_mutex_unlock(&test->queue->lock);
}
static gate loan_pending = GATE, release_loan = GATE;
static void hold_loan(void) {
    signal_gate(&loan_pending);
    wait_gate(&release_loan);
}
static void scratch_lanes(void) {
    queue q;
    create(&q,2,0);
    uint8_t storage[15] = {0};
    loan_test test = {.queue=&q.queue};
    rn_io_pool pool = {.context=&test, .take=borrow_overlap, .drop=return_overlap, .lock=&q.queue.lock};
    sample jobs[3];
    rn_m2v_buffer targets[3];
    for (size_t i = 0; i < 2; ++i) {
        q.uploads[i].pool = &pool;
        test.buffers[i] = (rn_m2v_buffer){.device=&q.device, .data=storage+7*i, .length=8, .owned=true};
    }
    for (size_t i = 0; i < 3; ++i) {
        init(&jobs[i],&q,8*i);
        targets[i]=(rn_m2v_buffer){.device=&q.device,.data=jobs[i].data,.length=8,.gpu_only=true};
        jobs[i].op.kind = RN_IO_BUFFER;
        jobs[i].op.target = (rn_io_resource){.device=&q.device,.storage=RN_IO_PRIVATE,
                                              .buffer=&targets[i],.length=8};
    }
    q.device.on_wait = hold_loan;
    assert(commit(&jobs[0]));
    wait_gate(&loan_pending);
    assert(commit(&jobs[1]));
    done(&jobs[1],EBUSY);
    assert(!jobs[1].stats.reads && test.returned == 1 && test.buffers[0].busy);
    pending(&jobs[0]);
    signal_gate(&release_loan);
    done(&jobs[0],0);
    assert(!memcmp(jobs[0].data,"ABCDEFGH",8) && !jobs[1].data[0]);
    assert(commit(&jobs[2]));
    done(&jobs[2],0);
    assert(!memcmp(jobs[2].data,"QRSTUVWX",8) && test.returned == 3);
    join_workers();
    close_gate(&loan_pending); close_gate(&release_loan);
    destroy(&q);
}

// The commit owns the last reference to this allocation. Its release
// destroys the very queue, job, resource, file and device that just ran.
typedef struct {
    sample s;
    queue q;
    rn_m2v_buffer buffer;
    int file;
} final_owner;

static gate holding = GATE, retire = GATE, in_handler = GATE, finish_handler = GATE;
static atomic_uint destroyed;
static void hold_final(void) {
    signal_gate(&holding);
    wait_gate(&retire);
}
static void notify_final(void *context) {
    final_owner *o = context;
    assert(!o->q.device.pending && o->q.device.buffers == 1);
    assert(!memcmp(o->s.data,"IJKLMNOP",8) && fcntl(o->file,F_GETFD) >= 0);
    notify(&o->s); // Includes self-wait, duplicate commit and cancellation.
    assert(!o->s.result && !destroyed);
}
static void release_final(void *context) {
    final_owner *o = context;
    release_owner(&o->s);
    rn_io_abandon(&o->s.job);
    destroy(&o->q);
    assert(!close(o->file));
    free(o);
    assert(destroyed++ == 0);
}
static void drop_last_owner(void) {
    final_owner *o = calloc(1,sizeof(*o));
    assert(o);
    o->file = dup(fd);
    assert(o->file >= 0);
    create(&o->q,1,1);
    init(&o->s,&o->q,8);
    o->q.device.on_wait = hold_final;
    o->buffer = (rn_m2v_buffer){.device=&o->q.device,.data=o->s.data,.length=8,.gpu_only=true};
    o->s.op.file.fd = o->file;
    o->s.op.kind = RN_IO_BUFFER;
    o->s.op.target = (rn_io_resource){.device=&o->q.device,.storage=RN_IO_PRIVATE,
                                      .buffer=&o->buffer,.length=8};
    o->s.handler = &in_handler;
    o->s.resume = &finish_handler;
    assert(rn_io_commit(&o->s.job,o,work,notify_final,release_final));
    // The caller cannot access o after the ownership transfer.
    wait_gate(&holding);
    assert(!destroyed);
    signal_gate(&retire);
    wait_gate(&in_handler);
    assert(!destroyed);
    signal_gate(&finish_handler);
    join_workers();
    assert(destroyed == 1);
    close_gate(&holding); close_gate(&retire); close_gate(&in_handler); close_gate(&finish_handler);
}

static gate event_waiting = GATE, event_sent = GATE, cancelling = GATE;
static int wait_timeline(const rn_m2v_event *event, uint64_t value, uint64_t ms) {
    assert(ms && ms <= 100);
    signal_gate(&event_waiting);
    wait_gate(&event_sent);
    return rn_m2v_event_value(event) >= value;
}
static int wait_slice(const rn_m2v_event *event, uint64_t value, uint64_t ms) {
    struct timespec end;
    assert(!clock_gettime(CLOCK_REALTIME, &end));
    end.tv_nsec += (long)ms * 1000000;
    if (end.tv_nsec >= 1000000000) { end.tv_nsec -= 1000000000; end.tv_sec++; }
    gate timeout = GATE;
    pthread_mutex_lock(&timeout.lock);
    while (!pthread_cond_timedwait(&timeout.cond, &timeout.lock, &end)) {}
    pthread_mutex_unlock(&timeout.lock);
    close_gate(&timeout);
    return rn_m2v_event_value(event) >= value;
}
static int wait_cancel(const rn_m2v_event *event, uint64_t value, uint64_t ms) {
    signal_gate(&cancelling);
    return wait_slice(event,value,ms);
}
static void timelines(void) {
    queue q;
    create(&q,2,0);
    rn_m2v_event e = {.device=&q.device, .wait=wait_timeline};
    sample reader, producer, stopped;
    init(&reader,&q,0); init(&producer,&q,0); init(&stopped,&q,0);
    reader.op=(rn_io_request){.kind=RN_IO_WAIT,.target.device=&q.device,.event=&e,.value=17};
    producer.op=(rn_io_request){.kind=RN_IO_SIGNAL,.target.device=&q.device,.event=&e,.value=18};
    assert(commit(&reader)); wait_gate(&event_waiting);
    pending(&reader);
    assert(commit(&producer)); done(&producer,0);
    signal_gate(&event_sent); done(&reader,0);
    e.wait=wait_cancel;
    stopped.op=(rn_io_request){.kind=RN_IO_WAIT,.target.device=&q.device,.event=&e,.value=19};
    assert(commit(&stopped)); wait_gate(&cancelling);
    rn_io_cancel(&stopped.job);
    done(&stopped,ECANCELED);
    assert(e.value == 18);
    join_workers();
    close_gate(&event_waiting); close_gate(&event_sent); close_gate(&cancelling);
    destroy(&q);
}

static void saturated(void) {
    queue q;
    create(&q,2,4);
    rn_m2v_event e = {.device=&q.device, .wait=wait_slice};
    sample readers[2], writer, after;
    gate start[] = {GATE, GATE}, ready = GATE, go = GATE;
    rn_io_request ops[2][3];
    uint8_t result[2][8] = {{0}};
    for (unsigned i=0; i<2; ++i) {
        sample *s = readers+i;
        init(s,&q,0);
        ops[i][0] = ops[i][2] = s->op;
        ops[i][1] = (rn_io_request){.kind=RN_IO_WAIT,.target.device=&q.device,.event=&e,.value=42};
        ops[i][2].bytes = result[i];
        ops[i][2].file.offset = 16;
        s->program = ops[i]; s->count = 3; s->entered = &start[i];
        assert(commit(s));
        wait_gate(&start[i]);
    }
    init(&writer,&q,0); init(&after,&q,8);
    writer.op = (rn_io_request){.kind=RN_IO_SIGNAL,.target.device=&q.device,.event=&e,.value=42};
    writer.entered=&ready; writer.go=&go;
    assert(commit(&writer));
    rn_io_barrier(&q.queue);
    assert(commit(&after));
    wait_gate(&ready); // A waiting lane had to yield for this to happen.
    pending(&after);
    assert(!after.ran);
    signal_gate(&go);
    done(&writer,0); done(&after,0);
    assert(e.value == 42 && !memcmp(after.data,"IJKLMNOP",8));
    for (unsigned i=0; i<2; ++i) {
        done(&readers[i],0);
        assert(readers[i].stats.reads == 2 && !memcmp(readers[i].data,"ABCDEFGH",8));
        assert(!memcmp(result[i],"QRSTUVWX",8));
        close_gate(&start[i]);
    }
    assert(readers[0].ran + readers[1].ran >= 3);
    join_workers();
    close_gate(&ready); close_gate(&go);
    destroy(&q);

    // A serial queue, or a barrier on a concurrent queue, must still
    // prevent a later job passing the waiter. Cancellation breaks the wait.
    for (unsigned width=1; width<=2; ++width) {
        create(&q,width,0);
        gate retry = GATE;
        init(readers,&q,0); init(&after,&q,8);
        readers->op = (rn_io_request){.kind=RN_IO_WAIT,.target.device=&q.device,.event=&e,.value=43};
        readers->retry = &retry;
        assert(commit(readers));
        if (width==2) rn_io_barrier(&q.queue);
        assert(commit(&after));
        wait_gate(&retry);
        pending(&after);
        assert(!after.ran);
        rn_io_cancel(&readers->job);
        done(readers,ECANCELED);
        done(&after,0);
        join_workers();
        close_gate(&retry);
        destroy(&q);
    }
}

enum { SUBMITTERS = 8 };
typedef struct {
    sample *s;
    gate *start, *committed, *observing;
    atomic_uint submitted, accepted, watchers;
    int expected;
} contention;

static void *submitter(void *context) {
    contention *test = context;
    sample *s = test->s;
    wait_gate(test->start);
    rn_io_enqueue(&s->job);
    if (test->expected) rn_io_cancel(&s->job);
    if (commit(s)) test->accepted++;
    assert(!rn_io_reject(&s->job,EFAULT)); // Closed regardless of who won.
    if (++test->submitted == SUBMITTERS) signal_gate(test->committed);
    wait_gate(s->handler);
    bool terminal;
    assert(rn_io_result(&s->job,&terminal) == test->expected && terminal);
    if (++test->watchers == SUBMITTERS) signal_gate(test->observing);
    assert(rn_io_wait(&s->job) == test->expected && atomic_load(&s->callback_done));
    return NULL;
}

static void competing_commits(void) {
    const int results[] = {0, ECANCELED, EXDEV};
    for (size_t k=0; k<sizeof(results)/sizeof(results[0]); ++k) {
        queue q;
        create(&q,2,2);
        gate start = GATE, committed = GATE, observing = GATE, handler = GATE, resume = GATE;
        sample ticket, s;
        init(&ticket,&q,0); init(&s,&q,8);
        rn_io_enqueue(&ticket.job);
        rn_io_barrier(&q.queue);
        if (results[k] == EXDEV) rn_io_reject(&s.job,EXDEV);
        s.handler = &handler; s.resume = &resume;
        pthread_t threads[SUBMITTERS];
        contention test = {.s=&s,.start=&start,.committed=&committed,.observing=&observing,
                           .expected=results[k]};
        for (int i=0; i<SUBMITTERS; ++i)
            assert(!pthread_create(threads+i,NULL,submitter,&test));
        signal_gate(&start);
        wait_gate(&committed);
        assert(test.accepted == 1 && !s.ran);
        pending(&s);
        assert(commit(&ticket));
        wait_gate(&observing);
        assert(!s.callback_done && !s.released && s.notified == 1);
        signal_gate(&resume);
        for (int i=0; i<SUBMITTERS; ++i) assert(!pthread_join(threads[i],NULL));
        done(&ticket,0); done(&s,results[k]);
        join_workers();
        assert(s.released == 1 && s.ran == !results[k]);
        if (!results[k]) assert(!memcmp(s.data,"IJKLMNOP",8));
        close_gate(&start); close_gate(&committed); close_gate(&observing);
        close_gate(&handler); close_gate(&resume);
        destroy(&q);
    }
}

static void stress(void) {
    queue q;
    create(&q,2,0);
    enum { COUNT = 96 };
    sample *jobs = calloc(COUNT,sizeof(*jobs));
    assert(jobs);
    for (int round = 0; round < 6; ++round) {
        for (int i = 0; i < COUNT; i++) {
            init(&jobs[i],&q,0);
            rn_io_enqueue(&jobs[i].job);
            if (!(i%11)) rn_io_barrier(&q.queue);
        }
        for (int i = COUNT-1; i >= 0; i--) assert(commit(&jobs[i]));
        for (int i = 0; i < COUNT; ++i) {
            if ((i+round)%2) rn_io_cancel(&jobs[i].job);
            if (!(i%3)) sched_yield();
        }
        for (int i = 0; i < COUNT; ++i) {
            int rc = rn_io_wait(&jobs[i].job);
            assert(!rc || (rc == ECANCELED && (i+round)%2));
            if (!rc) assert(!memcmp(jobs[i].data,"ABCDEFGH",8));
        }
        join_workers();
        for (int i = 0; i < COUNT; ++i) assert(jobs[i].released && jobs[i].notified == 1);
    }
    free(jobs);
    destroy(&q);
}

int main(void) {
    alarm(45);
    FILE *file = tmpfile();
    assert(file);
    fd = fileno(file);
    assert(write(fd, "ABCDEFGHIJKLMNOPQRSTUVWX", 24) == 24);
    order();
    barriers();
    rejection();
    callbacks();
    cancellation();
    scratch_lanes();
    drop_last_owner();
    timelines();
    saturated();
    competing_commits();
    stress();
    assert(!fclose(file));
    puts("I/O queues, barriers, shared events, first error, callback reentry, retirement and 576 racing jobs passed");
    return 0;
}
