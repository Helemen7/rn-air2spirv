// FIFO reservations with a bounded number of execution lanes. The executor
// schedules work asynchronously (GCD in production, pthreads in the tests).
// No queue lock is held while reading, waiting for the runtime or calling out.
#pragma once
#include <errno.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdatomic.h>
#include <stdint.h>

// Work normally returns an errno. RN_IO_DEFER means the lane is idle but
// the command is waiting for an event and retains its program and owner.
enum { RN_IO_LANES = 2, RN_IO_DEFER = -1 };
typedef struct rn_io_job rn_io_job;
typedef void (*rn_io_schedule)(void *executor, void (*invoke)(void *), void *arg);
typedef int (*rn_io_work)(void *owner, unsigned lane, const atomic_bool *cancel);
typedef void (*rn_io_callback)(void *owner);

typedef struct {
    pthread_mutex_t lock;
    pthread_cond_t changed;
    rn_io_job *head, *tail;
    rn_io_schedule schedule;
    void *executor;
    size_t limit, outstanding;
    unsigned width, busy;
    bool barrier, concurrent;
} rn_io_queue;

typedef enum {
    RN_IO_NEW, RN_IO_RESERVED, RN_IO_REJECTED, RN_IO_COMMITTED,
    RN_IO_RUNNING, RN_IO_NOTIFYING, RN_IO_FINISHED
} rn_io_state;

struct rn_io_job {
    rn_io_queue *queue;
    rn_io_job *prev, *next, *waiting_for;
    rn_io_state state;
    bool barrier;
    unsigned lane;
    atomic_bool cancel;
    int error;
    void *owner;
    rn_io_work work;
    rn_io_callback notify, release;
};

static inline int rn_io_queue_init(rn_io_queue *q, unsigned width, size_t limit,
                                   rn_io_schedule schedule, void *executor) {
    if (!width || width > RN_IO_LANES || !schedule) return EINVAL;
    *q = (rn_io_queue){.width=width, .limit=limit ? limit : SIZE_MAX,
                       .schedule=schedule, .executor=executor, .concurrent=width > 1};
    int rc = pthread_mutex_init(&q->lock, NULL);
    if (rc) return rc;
    rc = pthread_cond_init(&q->changed, NULL);
    if (rc) pthread_mutex_destroy(&q->lock);
    return rc;
}

static inline void rn_io_queue_destroy(rn_io_queue *q) {
    pthread_cond_destroy(&q->changed);
    pthread_mutex_destroy(&q->lock);
}

static inline void rn_io_job_init(rn_io_job *j, rn_io_queue *q) {
    *j = (rn_io_job){.queue=q};
    atomic_init(&j->cancel, false);
}

static inline void rn_io_barrier(rn_io_queue *q) {
    pthread_mutex_lock(&q->lock);
    q->barrier = true;
    pthread_mutex_unlock(&q->lock);
}

static inline bool rn_io_reject(rn_io_job *j, int error) {
    pthread_mutex_lock(&j->queue->lock);
    bool first = j->state < RN_IO_COMMITTED && !j->error;
    if (first) j->error = error;
    pthread_mutex_unlock(&j->queue->lock);
    return first;
}

static inline void rn_io_reserve_locked(rn_io_job *j) {
    rn_io_queue *q = j->queue;
    if (j->state != RN_IO_NEW) return;
    if (q->outstanding >= q->limit) {
        if (!j->error) j->error = EAGAIN;
        j->state = RN_IO_REJECTED;
        return;
    }
    q->outstanding++;
    j->barrier = q->barrier;
    q->barrier = false;
    j->prev = q->tail;
    if (q->tail) q->tail->next = j;
    else q->head = j;
    q->tail = j;
    j->state = RN_IO_RESERVED;
}

static inline void rn_io_enqueue(rn_io_job *j) {
    pthread_mutex_lock(&j->queue->lock);
    rn_io_reserve_locked(j);
    pthread_mutex_unlock(&j->queue->lock);
}

static inline void rn_io_unlink_locked(rn_io_job *j) {
    rn_io_queue *q = j->queue;
    if (j->prev) j->prev->next = j->next;
    else q->head = j->next;
    if (j->next) j->next->prev = j->prev;
    else q->tail = j->prev;
    j->prev = j->next = NULL;
}

static void rn_io_invoke(void *arg);

static inline void rn_io_pump_locked(rn_io_queue *q) {
    while (q->head && q->head->state == RN_IO_COMMITTED) {
        rn_io_job *j = q->head;
        if (j->barrier && q->busy) break;
        unsigned lane = 0;
        while (lane < q->width && (q->busy & (1u << lane))) lane++;
        if (lane == q->width) break;
        rn_io_unlink_locked(j);
        q->busy |= 1u << lane;
        j->lane = lane;
        j->state = RN_IO_RUNNING;
        q->schedule(q->executor, rn_io_invoke, j);
    }
}

// Uncommitted reservations are borrowed. Destruction withdraws the ticket
// without stranding later commits or losing a preceding queue barrier.
static inline void rn_io_abandon(rn_io_job *j) {
    rn_io_queue *q = j->queue;
    pthread_mutex_lock(&q->lock);
    if (j->state == RN_IO_RESERVED) {
        if (j->next) j->next->barrier |= j->barrier;
        else q->barrier |= j->barrier;
        rn_io_unlink_locked(j);
        q->outstanding--;
        j->state = RN_IO_NEW;
        rn_io_pump_locked(q);
    }
    pthread_mutex_unlock(&q->lock);
}

// A successful commit consumes one owner reference, returned after callbacks.
static inline bool rn_io_commit(rn_io_job *j, void *owner, rn_io_work work,
                                rn_io_callback notify, rn_io_callback release) {
    rn_io_queue *q = j->queue;
    pthread_mutex_lock(&q->lock);
    if (j->state >= RN_IO_COMMITTED) {
        pthread_mutex_unlock(&q->lock);
        return false;
    }
    rn_io_reserve_locked(j);
    j->owner = owner;
    j->work = work;
    j->notify = notify;
    j->release = release;
    if (j->state == RN_IO_REJECTED) {
        j->lane = RN_IO_LANES;
        j->state = RN_IO_RUNNING;
        q->schedule(q->executor, rn_io_invoke, j);
    } else {
        j->state = RN_IO_COMMITTED;
        rn_io_pump_locked(q);
    }
    pthread_mutex_unlock(&q->lock);
    return true;
}

static inline void rn_io_cancel(rn_io_job *j) {
    atomic_store_explicit(&j->cancel, true, memory_order_relaxed);
}

// A zero result is meaningful only after terminal becomes true.
static inline int rn_io_result(rn_io_job *j, bool *terminal) {
    pthread_mutex_lock(&j->queue->lock);
    *terminal = j->state >= RN_IO_NOTIFYING;
    int rc = j->error;
    pthread_mutex_unlock(&j->queue->lock);
    return rc;
}

// A handler may wait for itself or submit and wait for work on another
// queue. Break only actual cycles, not all waits made from a callback.
static _Thread_local rn_io_job *rn_io_notifying;
static pthread_mutex_t rn_io_wait_lock = PTHREAD_MUTEX_INITIALIZER;

static inline int rn_io_wait(rn_io_job *j) {
    rn_io_job *current = rn_io_notifying;
    bool cycle = false;
    if (current) {
        pthread_mutex_lock(&rn_io_wait_lock);
        for (rn_io_job *other = j; other; other = other->waiting_for) {
            if (other == current) { cycle = true; break; }
        }
        if (!cycle) current->waiting_for = j;
        pthread_mutex_unlock(&rn_io_wait_lock);
    }
    rn_io_queue *q = j->queue;
    pthread_mutex_lock(&q->lock);
    rn_io_state until = cycle ? RN_IO_NOTIFYING : RN_IO_FINISHED;
    while (j->state >= RN_IO_COMMITTED && j->state < until)
        pthread_cond_wait(&q->changed, &q->lock);
    int rc = j->state >= RN_IO_COMMITTED ? j->error : EINVAL;
    pthread_mutex_unlock(&q->lock);
    if (current && !cycle) {
        pthread_mutex_lock(&rn_io_wait_lock);
        current->waiting_for = NULL;
        pthread_mutex_unlock(&rn_io_wait_lock);
    }
    return rc;
}

// If all concurrent lanes wait for events, a later committed signal must
// still make progress. Rotate the waiter behind the runnable prefix only.
// A reservation or queue barrier is never passed, and an already satisfied
// barrier does not travel with the waiter. No new worker when nobody waits
// in line. The owner and outstanding count survive every rotation.
static inline bool rn_io_yield_lane(rn_io_job *j) {
    rn_io_queue *q = j->queue;
    if (!q->concurrent) return false;
    pthread_mutex_lock(&q->lock);
    rn_io_job *tail = q->head;
    if (!tail || tail->state != RN_IO_COMMITTED || tail->barrier) {
        pthread_mutex_unlock(&q->lock);
        return false;
    }
    while (tail->next && tail->next->state == RN_IO_COMMITTED && !tail->next->barrier)
        tail = tail->next;
    j->state = RN_IO_COMMITTED;
    j->barrier = false;
    j->prev = tail;
    j->next = tail->next;
    if (j->next) j->next->prev = j;
    else q->tail = j;
    tail->next = j;
    q->busy &= ~(1u << j->lane);
    rn_io_pump_locked(q);
    pthread_mutex_unlock(&q->lock);
    return true;
}

static void rn_io_invoke(void *arg) {
    rn_io_job *j = arg;
    rn_io_queue *q = j->queue;
    void *owner = j->owner;
    rn_io_callback release = j->release;
    int rc = j->error;
    while (!rc) {
        if (atomic_load_explicit(&j->cancel, memory_order_relaxed)) { rc = ECANCELED; break; }
        rc = j->work(owner, j->lane, &j->cancel);
        if (rc != RN_IO_DEFER) break;
        if (rn_io_yield_lane(j)) return;
        rc = 0;
    }

    pthread_mutex_lock(&q->lock);
    j->error = rc;
    j->state = RN_IO_NOTIFYING;
    if (j->lane != RN_IO_LANES) {
        q->busy &= ~(1u << j->lane);
        q->outstanding--;
        rn_io_pump_locked(q);
    }
    pthread_cond_broadcast(&q->changed);
    pthread_mutex_unlock(&q->lock);

    rn_io_job *prior = rn_io_notifying;
    rn_io_notifying = j;
    if (j->notify) j->notify(owner);
    rn_io_notifying = prior;

    pthread_mutex_lock(&q->lock);
    j->state = RN_IO_FINISHED;
    pthread_cond_broadcast(&q->changed);
    pthread_mutex_unlock(&q->lock);
    if (release) release(owner);
}
