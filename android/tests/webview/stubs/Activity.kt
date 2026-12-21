package android.app

import android.os.Looper

class Activity {
    val cacheDir = java.io.File(System.getProperty("java.io.tmpdir"))
    val mainLooper = Looper()
    val resources = android.content.res.Resources()
}
