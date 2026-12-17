package com.secureshield.scan

import android.content.Context
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import com.secureshield.core.Core

/**
 * Keeps virus definitions current: runs every hour (and at app start) when a
 * network is available. A failed check is retried by WorkManager with an
 * exponential backoff starting at 5 minutes. Every file is verified against
 * the pinned release key in the native core before it replaces the active
 * definitions.
 */
class DefinitionsWorker(ctx: Context, params: WorkerParameters) : CoroutineWorker(ctx, params) {
    override suspend fun doWork(): Result {
        val r = Core.updateDefinitions()
        return when {
            r.ok -> Result.success()
            // No server configured yet: nothing to retry until there is one.
            r.error?.contains("no definition source") == true -> Result.success()
            runAttemptCount < 8 -> Result.retry()
            else -> Result.failure()
        }
    }
}
