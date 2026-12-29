package jr.brian.faceship.game

import java.io.File
import java.io.IOException
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Whether a 64-bit little-endian ELF library defines a symbol in its dynamic symbol table
 * (`.dynsym`, found through the section headers). Every read is bounded by the file's length and
 * by caps on the tables, so a damaged or hostile file can't make it read or allocate much.
 */
object ElfExports {
    private const val ELF_HEADER_BYTES = 64
    private const val E_SHOFF = 0x28
    private const val E_SHENTSIZE = 0x3A
    private const val E_SHNUM = 0x3C
    private const val SECTION_HEADER_BYTES = 64
    private const val SH_TYPE = 4
    private const val SH_OFFSET = 0x18
    private const val SH_SIZE = 0x20
    private const val SH_LINK = 0x28
    private const val SH_ENTSIZE = 0x38
    private const val SHT_STRTAB = 3
    private const val SHT_DYNSYM = 11
    private const val SYMBOL_BYTES = 24
    private const val ST_INFO = 4
    private const val ST_SHNDX = 6
    private const val SHN_UNDEF = 0
    private const val STB_GLOBAL = 1
    private const val STB_WEAK = 2
    private const val BIND_SHIFT = 4
    private const val BYTE_MASK = 0xFF
    private const val SHORT_MASK = 0xFFFF
    private const val INT_MASK = 0xFFFFFFFFL
    private const val MAX_SECTIONS = 4096
    private const val MAX_SECTION_HEADER_BYTES = 256
    private const val SYMBOLS_PER_READ = 4096

    /** Far above a real game library's tables (about 1.2 MB of symbols and 0.6 MB of names). */
    const val MAX_TABLE_BYTES = 32L * 1024 * 1024

    /** True if [file] defines [symbol] as a global or weak dynamic symbol; false for anything malformed. */
    @Throws(IOException::class)
    fun defines(file: File, symbol: String): Boolean = RandomAccessFile(file, "r").use { defines(it, symbol) }

    private fun defines(raf: RandomAccessFile, symbol: String): Boolean {
        val length = raf.length()
        if (length < ELF_HEADER_BYTES) return false
        val header = raf.readAt(0, ELF_HEADER_BYTES)
        if (GameLibrary.headerProblem(header) != null) return false
        val ehdr = header.littleEndian()
        val shoff = ehdr.getLong(E_SHOFF)
        val shentsize = ehdr.getShort(E_SHENTSIZE).toInt() and SHORT_MASK
        val shnum = ehdr.getShort(E_SHNUM).toInt() and SHORT_MASK
        if (shoff <= 0 || shnum == 0 || shnum > MAX_SECTIONS) return false
        if (shentsize < SECTION_HEADER_BYTES || shentsize > MAX_SECTION_HEADER_BYTES) return false
        if (!fits(shoff, shnum.toLong() * shentsize, length)) return false
        val sections = raf.readAt(shoff, shnum * shentsize).littleEndian()
        val name = symbol.toByteArray(Charsets.US_ASCII)
        for (index in 0 until shnum) {
            val base = index * shentsize
            if (sections.getInt(base + SH_TYPE) != SHT_DYNSYM) continue
            val link = sections.getInt(base + SH_LINK)
            if (link !in 0 until shnum) continue
            val strBase = link * shentsize
            if (sections.getInt(strBase + SH_TYPE) != SHT_STRTAB) continue
            val table = Table(
                offset = sections.getLong(base + SH_OFFSET),
                size = sections.getLong(base + SH_SIZE),
                entrySize = sections.getLong(base + SH_ENTSIZE),
            )
            val strings = Table(sections.getLong(strBase + SH_OFFSET), sections.getLong(strBase + SH_SIZE), 1)
            if (table.usable(length) && strings.usable(length) && table.entrySize >= SYMBOL_BYTES &&
                scan(raf, table, raf.readAt(strings.offset, strings.size.toInt()), name)
            ) {
                return true
            }
        }
        return false
    }

    private class Table(val offset: Long, val size: Long, val entrySize: Long) {
        fun usable(length: Long): Boolean = size in 1..MAX_TABLE_BYTES && entrySize > 0 && fits(offset, size, length)
    }

    /** Reads [table] a slice at a time and looks each defined global or weak symbol's name up. */
    private fun scan(raf: RandomAccessFile, table: Table, strings: ByteArray, name: ByteArray): Boolean {
        val entry = table.entrySize.toInt()
        val count = table.size / entry
        var done = 0L
        while (done < count) {
            val batch = minOf(SYMBOLS_PER_READ.toLong(), count - done).toInt()
            val symbols = raf.readAt(table.offset + done * entry, batch * entry).littleEndian()
            for (i in 0 until batch) {
                val base = i * entry
                val bind = (symbols.get(base + ST_INFO).toInt() and BYTE_MASK) shr BIND_SHIFT
                val section = symbols.getShort(base + ST_SHNDX).toInt() and SHORT_MASK
                if (section == SHN_UNDEF || (bind != STB_GLOBAL && bind != STB_WEAK)) continue
                if (nameAt(strings, symbols.getInt(base).toLong() and INT_MASK, name)) return true
            }
            done += batch
        }
        return false
    }

    /** True if [strings] holds [name] followed by its terminating zero at [offset]. */
    internal fun nameAt(strings: ByteArray, offset: Long, name: ByteArray): Boolean {
        if (offset < 0 || offset + name.size >= strings.size) return false
        val start = offset.toInt()
        if (strings[start + name.size].toInt() != 0) return false
        return name.indices.all { strings[start + it] == name[it] }
    }

    private fun fits(offset: Long, size: Long, length: Long): Boolean =
        offset >= 0 && size >= 0 && offset <= length && size <= length - offset

    private fun RandomAccessFile.readAt(offset: Long, size: Int): ByteArray {
        val bytes = ByteArray(size)
        seek(offset)
        readFully(bytes)
        return bytes
    }

    private fun ByteArray.littleEndian(): ByteBuffer = ByteBuffer.wrap(this).order(ByteOrder.LITTLE_ENDIAN)
}
