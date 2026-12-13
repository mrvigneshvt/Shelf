package dev.tn3w.shelf.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

private const val ROW_SIZE = 6

private fun story(work: Int, vararg tags: String) =
    Fixture(work, "Story $work", "Writer $work", tags.toList(), score = 200 - work)

private val STORIES = (1..60).map { story(it, "fiction", "fantasy") } +
    (61..100).map { story(it, "fiction", "space") }

class HomeRowRepeatsTest {
    private val recommender = Recommender(catalogue(STORIES))

    private fun assertFullDistinctRows(rows: List<HomeRow>) {
        val works = rows.flatMap { row -> row.books.map { it.work } }
        assertEquals(works.distinct(), works)
        assertTrue(rows.count { it.kind == RowKind.Genre } >= 2)
        assertTrue(rows.all { it.books.size == ROW_SIZE })
    }

    @Test
    fun rowsForNewReadersStayFullWithoutRepeats() {
        assertFullDistinctRows(recommender.rows(emptyList(), size = ROW_SIZE))
    }

    @Test
    fun rowsForReadersStayFullWithoutRepeatsOrSavedBooks() {
        val saved = (1..40).map { Saved(it, Shelf.Want, 0) } + Saved(41, Shelf.Read, 0)
        val rows = recommender.rows(saved, seed = 7, size = ROW_SIZE)

        assertFullDistinctRows(rows)
        assertTrue(rows.flatMap { it.books }.none { it.work <= 41 })
    }
}
