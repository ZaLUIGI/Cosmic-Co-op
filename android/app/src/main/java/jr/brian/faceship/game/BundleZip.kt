package jr.brian.faceship.game

import java.io.EOFException
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.channels.FileChannel
import java.util.zip.Inflater
import java.util.zip.InflaterInputStream

/** One file or folder in a [BundleZip], as its central directory lists it. */
data class BundleZipEntry(
    val name: String,
    val method: Int,
    val crc: Long,
    val compressedSize: Long,
    val size: Long,
    val localHeaderOffset: Long,
) {
    val isDirectory: Boolean get() = name.endsWith('/')
}

/**
 * Reads a zip straight from a seekable [channel] (a file, or the descriptor a picked document
 * gives), so a bundle of several GB is never copied first. Reads the central directory (Zip64
 * too) and streams one entry at a time; sizes come from the directory, so the caller can check
 * free space before unpacking and cap each entry at its stated size. Stored and deflated entries
 * only; encrypted or split zips are [BundleProblem.Unsupported].
 */
class BundleZip(private val channel: FileChannel, private val maxEntries: Int = MAX_ENTRIES) {

    private val length: Long = channel.size()

    /** Every entry in directory order; throws [BundleImportException] for a damaged or unsupported zip. */
    fun entries(): List<BundleZipEntry> {
        val end = findEnd() ?: throw BundleImportException(BundleProblem.NotAZip)
        val directory = readAt(end.directoryOffset, end.directorySize.toInt())
        val entries = ArrayList<BundleZipEntry>(end.entries.toInt())
        repeat(end.entries.toInt()) { entries += readEntry(directory) }
        return entries
    }

    /** The data of [entry], inflated; at most [BundleZipEntry.size] bytes are expected from it. */
    fun open(entry: BundleZipEntry): InputStream {
        val header = readAt(entry.localHeaderOffset, LOCAL_HEADER_BYTES)
        if (header.int != LOCAL_SIGNATURE) throw damaged()
        val nameLength = header.getShort(LOCAL_NAME_LENGTH).toUnsigned()
        val extraLength = header.getShort(LOCAL_EXTRA_LENGTH).toUnsigned()
        val start = entry.localHeaderOffset + LOCAL_HEADER_BYTES + nameLength + extraLength
        if (start + entry.compressedSize > length) throw damaged()
        val raw = RangeStream(channel, start, entry.compressedSize)
        return when (entry.method) {
            METHOD_STORED -> raw
            else -> EntryInflaterStream(raw)
        }
    }

    private data class End(val entries: Long, val directorySize: Long, val directoryOffset: Long)

    private fun findEnd(): End? {
        if (length < END_BYTES) return null
        val searched = minOf(length, (END_BYTES + MAX_COMMENT).toLong()).toInt()
        val tail = readAt(length - searched, searched)
        var at = searched - END_BYTES
        while (at >= 0 && tail.getInt(at) != END_SIGNATURE) at--
        if (at < 0) return null
        val endOffset = length - searched + at
        val disk = tail.getShort(at + END_DISK).toUnsigned()
        val directoryDisk = tail.getShort(at + END_DIRECTORY_DISK).toUnsigned()
        var entries = tail.getShort(at + END_ENTRIES).toUnsigned().toLong()
        var size = tail.getInt(at + END_DIRECTORY_SIZE).unsigned()
        var offset = tail.getInt(at + END_DIRECTORY_OFFSET).unsigned()
        val zip64 = entries == SHORT_MAX || size == INT_MAX || offset == INT_MAX
        if (zip64) {
            val locatorOffset = endOffset - ZIP64_LOCATOR_BYTES
            if (locatorOffset < 0) throw damaged()
            val locator = readAt(locatorOffset, ZIP64_LOCATOR_BYTES)
            if (locator.int != ZIP64_LOCATOR_SIGNATURE) throw damaged()
            val recordOffset = locator.getLong(ZIP64_LOCATOR_RECORD)
            if (recordOffset < 0 || recordOffset + ZIP64_END_BYTES > locatorOffset) throw damaged()
            val record = readAt(recordOffset, ZIP64_END_BYTES)
            if (record.int != ZIP64_END_SIGNATURE) throw damaged()
            if (record.getInt(ZIP64_END_DISK) != 0 || record.getInt(ZIP64_END_DIRECTORY_DISK) != 0) throw unsupported()
            entries = record.getLong(ZIP64_END_ENTRIES)
            size = record.getLong(ZIP64_END_DIRECTORY_SIZE)
            offset = record.getLong(ZIP64_END_DIRECTORY_OFFSET)
        } else if (disk != 0 || directoryDisk != 0) {
            throw unsupported()
        }
        if (entries < 0 || entries > maxEntries) throw BundleImportException(BundleProblem.TooLarge)
        if (size < 0 || size > MAX_DIRECTORY_BYTES || offset < 0 || offset + size > endOffset) throw damaged()
        return End(entries, size, offset)
    }

    private fun readEntry(directory: ByteBuffer): BundleZipEntry {
        if (directory.remaining() < DIRECTORY_HEADER_BYTES) throw damaged()
        val at = directory.position()
        if (directory.getInt(at) != DIRECTORY_SIGNATURE) throw damaged()
        val flags = directory.getShort(at + DIR_FLAGS).toUnsigned()
        val method = directory.getShort(at + DIR_METHOD).toUnsigned()
        val crc = directory.getInt(at + DIR_CRC).unsigned()
        var compressed = directory.getInt(at + DIR_COMPRESSED).unsigned()
        var size = directory.getInt(at + DIR_SIZE).unsigned()
        val nameLength = directory.getShort(at + DIR_NAME_LENGTH).toUnsigned()
        val extraLength = directory.getShort(at + DIR_EXTRA_LENGTH).toUnsigned()
        val commentLength = directory.getShort(at + DIR_COMMENT_LENGTH).toUnsigned()
        val disk = directory.getShort(at + DIR_DISK).toUnsigned()
        var offset = directory.getInt(at + DIR_LOCAL_OFFSET).unsigned()
        val total = DIRECTORY_HEADER_BYTES + nameLength + extraLength + commentLength
        if (directory.remaining() < total) throw damaged()
        val name = ByteArray(nameLength).also { directory.position(at + DIRECTORY_HEADER_BYTES); directory.get(it) }
        // Zip64: the extra field holds, in this order, each of the three that is all ones above.
        var extraAt = at + DIRECTORY_HEADER_BYTES + nameLength
        val extraEnd = extraAt + extraLength
        while (extraAt + EXTRA_HEADER_BYTES <= extraEnd) {
            val id = directory.getShort(extraAt).toUnsigned()
            val dataLength = directory.getShort(extraAt + 2).toUnsigned()
            var field = extraAt + EXTRA_HEADER_BYTES
            val fieldEnd = field + dataLength
            if (fieldEnd > extraEnd) throw damaged()
            if (id == ZIP64_EXTRA_ID) {
                if (size == INT_MAX && field + LONG_BYTES <= fieldEnd) size = directory.getLong(field).also { field += LONG_BYTES }
                if (compressed == INT_MAX && field + LONG_BYTES <= fieldEnd) compressed = directory.getLong(field).also { field += LONG_BYTES }
                if (offset == INT_MAX && field + LONG_BYTES <= fieldEnd) offset = directory.getLong(field)
            }
            extraAt = fieldEnd
        }
        directory.position(at + total)
        if (flags and FLAG_ENCRYPTED != 0 || disk != 0) throw unsupported()
        if (method != METHOD_STORED && method != METHOD_DEFLATED) throw unsupported()
        if (size < 0 || compressed < 0 || offset < 0 || offset + LOCAL_HEADER_BYTES > length) throw damaged()
        if (method == METHOD_STORED && size != compressed) throw damaged()
        return BundleZipEntry(String(name, Charsets.UTF_8), method, crc, compressed, size, offset)
    }

    private fun readAt(position: Long, size: Int): ByteBuffer {
        val buffer = ByteBuffer.allocate(size).order(ByteOrder.LITTLE_ENDIAN)
        var at = position
        while (buffer.hasRemaining()) {
            val read = channel.read(buffer, at)
            if (read < 0) throw damaged(EOFException("zip ends early"))
            at += read
        }
        buffer.flip()
        return buffer
    }

    /** [size] bytes of the channel from [start], read by position so the channel is never moved. */
    private class RangeStream(private val channel: FileChannel, start: Long, size: Long) : InputStream() {
        private var position = start
        private var left = size

        override fun read(): Int {
            val one = ByteArray(1)
            return if (read(one, 0, 1) < 0) -1 else one[0].toInt() and BYTE_MASK
        }

        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (left <= 0) return -1
            val wanted = minOf(len.toLong(), left).toInt()
            val read = channel.read(ByteBuffer.wrap(b, off, wanted), position)
            if (read < 0) throw EOFException("zip ends early")
            position += read
            left -= read
            return read
        }
    }

    /** Raw deflate, fed one dummy byte at the end the way java.util.zip.ZipFile does; frees its inflater on close. */
    private class EntryInflaterStream(input: InputStream) : InflaterInputStream(input, Inflater(true), INFLATE_BUFFER) {
        private var ended = false

        override fun fill() {
            if (ended) throw EOFException("deflated data ends early")
            len = `in`.read(buf, 0, buf.size)
            if (len < 0) {
                buf[0] = 0
                len = 1
                ended = true
            }
            inf.setInput(buf, 0, len)
        }

        override fun close() {
            try {
                super.close()
            } finally {
                inf.end()
            }
        }
    }

    companion object {
        /** No bundle comes near this; a zip listing more is not one. */
        const val MAX_ENTRIES = 500_000
        private const val MAX_DIRECTORY_BYTES = 128L * 1024 * 1024

        private const val METHOD_STORED = 0
        private const val METHOD_DEFLATED = 8
        private const val FLAG_ENCRYPTED = 1

        private const val LOCAL_SIGNATURE = 0x04034b50
        private const val LOCAL_HEADER_BYTES = 30
        private const val LOCAL_NAME_LENGTH = 26
        private const val LOCAL_EXTRA_LENGTH = 28

        private const val DIRECTORY_SIGNATURE = 0x02014b50
        private const val DIRECTORY_HEADER_BYTES = 46
        private const val DIR_FLAGS = 8
        private const val DIR_METHOD = 10
        private const val DIR_CRC = 16
        private const val DIR_COMPRESSED = 20
        private const val DIR_SIZE = 24
        private const val DIR_NAME_LENGTH = 28
        private const val DIR_EXTRA_LENGTH = 30
        private const val DIR_COMMENT_LENGTH = 32
        private const val DIR_DISK = 34
        private const val DIR_LOCAL_OFFSET = 42

        private const val END_SIGNATURE = 0x06054b50
        private const val END_BYTES = 22
        private const val MAX_COMMENT = 0xFFFF
        private const val END_DISK = 4
        private const val END_DIRECTORY_DISK = 6
        private const val END_ENTRIES = 10
        private const val END_DIRECTORY_SIZE = 12
        private const val END_DIRECTORY_OFFSET = 16

        private const val ZIP64_LOCATOR_SIGNATURE = 0x07064b50
        private const val ZIP64_LOCATOR_BYTES = 20
        private const val ZIP64_LOCATOR_RECORD = 8
        private const val ZIP64_END_SIGNATURE = 0x06064b50
        private const val ZIP64_END_BYTES = 56
        private const val ZIP64_END_DISK = 16
        private const val ZIP64_END_DIRECTORY_DISK = 20
        private const val ZIP64_END_ENTRIES = 32
        private const val ZIP64_END_DIRECTORY_SIZE = 40
        private const val ZIP64_END_DIRECTORY_OFFSET = 48
        private const val ZIP64_EXTRA_ID = 0x0001

        private const val EXTRA_HEADER_BYTES = 4
        private const val LONG_BYTES = 8
        private const val SHORT_MAX = 0xFFFFL
        private const val INT_MAX = 0xFFFFFFFFL
        private const val BYTE_MASK = 0xFF
        private const val SHORT_MASK = 0xFFFF
        private const val INFLATE_BUFFER = 64 * 1024

        private fun Short.toUnsigned(): Int = toInt() and SHORT_MASK

        private fun Int.unsigned(): Long = toLong() and INT_MAX

        private fun damaged(cause: Throwable? = null) = BundleImportException(BundleProblem.NotAZip, cause)

        private fun unsupported() = BundleImportException(BundleProblem.Unsupported)
    }
}
