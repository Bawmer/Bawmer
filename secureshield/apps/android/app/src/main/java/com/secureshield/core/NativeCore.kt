package com.secureshield.core

import android.net.VpnService

/** JNI surface of libss_mobile.so (crates/ss-mobile/src/jni.rs). JSON in, JSON out. */
object NativeCore {
    init {
        System.loadLibrary("ss_mobile")
    }

    @JvmStatic external fun open(dataDir: String, devKeysJson: String): String
    @JvmStatic external fun call(name: String, argsJson: String): String
    @JvmStatic external fun installBundle(data: ByteArray, onlyIfNewer: Boolean): String
    @JvmStatic external fun scanBytes(name: String, data: ByteArray): String
    @JvmStatic external fun vpnStart(fd: Int, service: VpnService): String
    @JvmStatic external fun version(): String
}
