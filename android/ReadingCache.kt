package dev.collie.prototype

import java.io.*
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.zip.GZIPInputStream

/** No cookies or tunnel addresses on disk. See worker/download.rs for the
 * matching Rex file format. Reports and files reserve 80 and 20 MiB. */
internal class ReadingCache(val root: File, private val limit: Long = 80L * 1024 * 1024) {
    private val pages = File(root, "pages")
    private val savings = File(root, "report-savings")
    data class Entry(val file: File, val server: String, val title: String, val path: String,
                     val mime: String, val tag: String, val size: Long, val wire: Long, val date: Long,
                     val offset: Long) {
        fun stream(): InputStream {
            val input = file.inputStream()
            try {
                input.channel.position(offset)
                file.setLastModified(System.currentTimeMillis())
                return input
            } catch (e: IOException) { input.close(); throw e }
        }
    }

    private fun read(file: File): Entry? = runCatching {
        DataInputStream(file.inputStream()).use { input ->
            val length = input.readInt()
            if (length !in 1..16384) return null
            val fields = ByteArray(length).also { input.readFully(it) }.toString(Charsets.UTF_8).split('\t')
            if (fields.size != 8) return null
            val entry = Entry(file, fields[0], fields[1], fields[2], fields[3], fields[4],
                fields[5].toLong(), fields[6].toLong(), fields[7].toLong(), length + 4L)
            entry.takeIf { it.size >= 0 && it.offset + it.size == file.length() }
        }
    }.getOrNull()

    private fun page(server: String, path: String): File {
        val digest = MessageDigest.getInstance("SHA-256").digest("$server\n$path".toByteArray())
        return File(pages, digest.joinToString("") { (it.toInt() and 255).toString(16).padStart(2, '0') })
    }

    fun lookup(server: String, path: String): Entry? =
        read(page(server, path))?.takeIf { it.server == server && it.path == path }

    private fun copies() = listOf(pages, File(root, "files")).flatMap {
        it.listFiles()?.filter { f -> f.name.matches(KEY) }.orEmpty()
    }

    fun library() = copies().sortedByDescending { it.lastModified() }.mapNotNull(::read)
    fun saved(key: String) = if (KEY.matches(key)) copies().find { it.name == key }?.let(::read) else null
    fun savedBytes() = listOf(savings, File(root, "file-savings")).sumOf {
        runCatching { it.readText().toLong() }.getOrDefault(0L)
    }

    @Synchronized fun clear() {
        copies().forEach { it.delete() }
        savings.delete()
        File(root, "file-savings").delete()
    }

    @Synchronized private fun count(bytes: Long) {
        if (bytes <= 0) return
        runCatching {
            val previous = savings.takeIf { it.exists() }?.readText()?.toLongOrNull() ?: 0
            savings.writeText((previous + bytes).toString())
        }
    }

    @Synchronized private fun store(server: String, title: String, path: String, mime: String,
                                    tag: String, wire: Long, data: ByteArray) {
        val fields = listOf(server, title.take(200).replace(Regex("\\p{Cntrl}"), " "), path, mime,
            tag, data.size.toString(), wire.toString(), System.currentTimeMillis().toString())
        if (fields.any { value -> value.any { it.isISOControl() } }) return
        val header = fields.joinToString("\t").toByteArray()
        if (header.size > 16384 || header.size + 4L + data.size > limit) return
        pages.mkdirs()
        val temp = File.createTempFile("new", ".tmp", pages)
        try {
            DataOutputStream(temp.outputStream()).use {
                it.writeInt(header.size)
                it.write(header)
                it.write(data)
            }
            if (!temp.renameTo(page(server, path))) return
            val files = pages.listFiles().orEmpty().sortedByDescending { it.lastModified() }
            var total = 0L
            for ((i, file) in files.withIndex()) {
                if (i >= 512 || total + file.length() > limit) file.delete() else total += file.length()
            }
        } finally { temp.delete() }
    }

    data class Body(val mime: String, val tag: String?, val stream: InputStream)
    class Status(val code: Int) : IOException()

    // Runs on WebView's interception thread. Keep large responses streaming.
    fun fetch(address: String, server: String, title: String, force: Boolean, html: Boolean): Body {
        val url = URL(address)
        val path = url.file
        val previous = if (!force && server.isNotEmpty()) lookup(server, path) else null
        val connection = url.openConnection(java.net.Proxy.NO_PROXY) as HttpURLConnection
        connection.instanceFollowRedirects = false
        connection.useCaches = false
        connection.connectTimeout = 5000
        connection.readTimeout = 15000
        connection.setRequestProperty("Accept-Encoding", "gzip")
        if (previous != null) connection.setRequestProperty("If-None-Match", previous.tag)
        var streaming = false
        try {
            val code = connection.responseCode
            if (code == 304 && previous != null) {
                if (html && previous.mime != "text/html") throw Status(502)
                val input = synchronized(this) {
                    if (lookup(server, path)?.tag == previous.tag) runCatching { previous.stream() }.getOrNull() else null
                }
                if (input == null) {
                    connection.disconnect()
                    return fetch(address, server, title, true, html)
                }
                count(previous.wire)
                return Body(previous.mime, previous.tag, input)
            }
            if (code != 200) {
                if (server.isNotEmpty() && code in listOf(401, 403, 404, 410)) page(server, path).delete()
                throw Status(code)
            }
            val mime = connection.contentType.orEmpty().substringBefore(';').trim().lowercase()
            if (mime.isBlank() || (html && mime != "text/html")) throw Status(502)
            val tag = connection.getHeaderField("ETag")
            val wire = connection.contentLengthLong
            val input = if (connection.contentEncoding.equals("gzip", true))
                GZIPInputStream(connection.inputStream) else connection.inputStream
            val max = 16 * 1024 * 1024
            val prefix = ByteArrayOutputStream()
            if (server.isNotEmpty() && !tag.isNullOrBlank() && wire in 0..max.toLong()) {
                val buffer = ByteArray(32768)
                while (prefix.size() <= max) {
                    val n = input.read(buffer)
                    if (n < 0) {
                        input.close()
                        val data = prefix.toByteArray()
                        if (connection.contentEncoding == null && data.size.toLong() != wire) throw EOFException()
                        runCatching { store(server, title, path, mime, tag, wire, data) }
                        count(data.size - wire)
                        return Body(mime, tag, data.inputStream())
                    }
                    prefix.write(buffer, 0, n)
                }
            }
            val full = if (prefix.size() == 0) input else SequenceInputStream(prefix.toByteArray().inputStream(), input)
            streaming = true
            return Body(mime, tag, object : FilterInputStream(full) {
                override fun close() { try { super.close() } finally { connection.disconnect() } }
            })
        } finally { if (!streaming) connection.disconnect() }
    }

    companion object { private val KEY = Regex("[0-9a-f]{64}") }
}
