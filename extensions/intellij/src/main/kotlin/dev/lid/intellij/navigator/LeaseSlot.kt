package dev.lid.intellij.navigator

import com.intellij.openapi.Disposable
import com.intellij.openapi.util.Disposer

/**
 * At most one keep-alive lease, on one server or on nothing.
 *
 * [acquire] takes a lease on a server; [identity] says which server an item
 * is, so holding the same one again keeps the lease. Once [close]d, the slot
 * releases what it holds and never acquires again: a sync that raced the
 * panel's dispose cannot leave a lease nobody releases.
 */
internal class LeaseSlot<T : Any>(
    private val acquire: (T) -> Disposable,
    private val identity: (T) -> Any?,
) {
    private var lease: Disposable? = null
    private var held: Any? = null
    private var closed = false

    /** Hold a lease on [item], or on nothing when it is null. */
    @Synchronized
    fun hold(item: T?) {
        if (item != null && !closed && identity(item) === held) return
        lease?.let { Disposer.dispose(it) }
        lease = null
        held = null
        if (item != null && !closed) {
            lease = acquire(item)
            held = identity(item)
        }
    }

    /** Release the lease and refuse every later one. */
    @Synchronized
    fun close() {
        closed = true
        hold(null)
    }
}
