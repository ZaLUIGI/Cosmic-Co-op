package jr.brian.faceship.game

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest

/** A dynamic symbol for [syntheticElf]: [defined] puts it in a section, else it is an import. */
data class TestSymbol(val name: String, val defined: Boolean = true, val bind: Int = STB_GLOBAL)

/** What a game library built for this app exports: `SDL_main` and the contract stamp. */
val GAME_SYMBOLS = listOf(TestSymbol("SDL_main"), TestSymbol(GameLibrary.CONTRACT_SYMBOL))

/** A library's checksum as a bundle's manifest has it. */
fun sha256(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

const val STB_LOCAL = 0
const val STB_GLOBAL = 1
const val STB_WEAK = 2

private const val EHDR = 64
private const val SHDR = 64
private const val SYM = 24
private const val SHT_STRTAB = 3
private const val SHT_DYNSYM = 11
private const val STT_FUNC = 2
private const val TEXT_SECTION: Short = 3

/**
 * The smallest 64-bit little-endian arm64 shared object [ElfExports] reads: an ELF header, a
 * `.dynstr`, a `.dynsym` with [symbols] and section headers (null, dynstr, dynsym, a stand-in
 * text section). Built from scratch, so no real game library is ever needed. [sections] false
 * leaves the section headers out; [padding] adds bytes at the end.
 */
fun syntheticElf(symbols: List<TestSymbol>, sections: Boolean = true, padding: Int = 0, machine: Int = 183): ByteArray {
    val names = ByteArrayOutputStream().apply { write(0) }
    val nameOffsets = symbols.map { symbol ->
        names.size().also {
            names.write(symbol.name.toByteArray(Charsets.US_ASCII))
            names.write(0)
        }
    }
    val dynstr = names.toByteArray()
    val dynstrOffset = EHDR
    val dynsymOffset = align(dynstrOffset + dynstr.size)
    val dynsymSize = SYM * (symbols.size + 1)
    val shoff = align(dynsymOffset + dynsymSize)
    val shnum = if (sections) 4 else 0
    val total = shoff + shnum * SHDR + padding
    val out = ByteBuffer.allocate(total).order(ByteOrder.LITTLE_ENDIAN)
    out.put(0, 0x7F).put(1, 'E'.code.toByte()).put(2, 'L'.code.toByte()).put(3, 'F'.code.toByte())
    out.put(4, 2).put(5, 1).put(6, 1)
    out.putShort(16, 3).putShort(18, machine.toShort()).putInt(20, 1)
    out.putLong(0x28, if (sections) shoff.toLong() else 0L)
    out.putShort(0x34, EHDR.toShort()).putShort(0x3A, SHDR.toShort()).putShort(0x3C, shnum.toShort())
    out.position(dynstrOffset)
    out.put(dynstr)
    symbols.forEachIndexed { index, symbol ->
        val base = dynsymOffset + SYM * (index + 1)
        out.putInt(base, nameOffsets[index])
        out.put(base + 4, ((symbol.bind shl 4) or STT_FUNC).toByte())
        out.putShort(base + 6, if (symbol.defined) TEXT_SECTION else 0)
        out.putLong(base + 8, if (symbol.defined) 0x1000L + index else 0L)
    }
    if (sections) {
        section(out, shoff + SHDR, SHT_STRTAB, dynstrOffset, dynstr.size, link = 0, entsize = 0)
        section(out, shoff + 2 * SHDR, SHT_DYNSYM, dynsymOffset, dynsymSize, link = 1, entsize = SYM)
        section(out, shoff + 3 * SHDR, type = 1, offset = 0, size = 0, link = 0, entsize = 0)
    }
    return out.array()
}

/** Overwrites the section header at [index] of an ELF from [syntheticElf] with [type], [offset] and [size]. */
fun ByteArray.withSection(index: Int, type: Int, offset: Long, size: Long, link: Int, entsize: Long = SYM.toLong()): ByteArray {
    val buffer = ByteBuffer.wrap(copyOf()).order(ByteOrder.LITTLE_ENDIAN)
    val base = buffer.getLong(0x28).toInt() + index * SHDR
    buffer.putInt(base + 4, type).putLong(base + 0x18, offset).putLong(base + 0x20, size)
    buffer.putInt(base + 0x28, link).putLong(base + 0x38, entsize)
    return buffer.array()
}

private fun section(out: ByteBuffer, base: Int, type: Int, offset: Int, size: Int, link: Int, entsize: Int) {
    out.putInt(base + 4, type)
    out.putLong(base + 0x18, offset.toLong())
    out.putLong(base + 0x20, size.toLong())
    out.putInt(base + 0x28, link)
    out.putLong(base + 0x38, entsize.toLong())
}

private fun align(value: Int): Int = (value + 7) and 7.inv()
