package dev.tn3w.shelf.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

private val FANTASY = listOf("fiction", "fantasy", "magic")

private fun fantasy(work: Int, series: String? = null): Fixture {
    val score = if (series == null) 1 + work % 7 else 0
    return Fixture(work, "Tale $work", "Writer $work", FANTASY, series, score = score)
}

private fun space(work: Int) =
    Fixture(work, "Orbit $work", "Pilot $work", listOf("fiction", "space"), score = 9)

private val BOOKS = listOf(1, 2, 3).map { fantasy(it, "Ember") } +
    listOf(11, 12).map { fantasy(it, "Frost") } +
    (20..29).map(::fantasy) +
    (40..45).map(::space)

private val shelfCatalogue = catalogue(BOOKS)
private val recommender = Recommender(shelfCatalogue)

private val LIBRARY = setOf(1, 11)

private fun rows(hidden: Set<Int> = emptySet()) =
    recommender.rows(LIBRARY.map { Saved(it, Shelf.Read, 0) }, seed = 7, hidden = hidden)

private fun List<HomeRow>.works() = map { row -> row.kind to row.books.map { it.work } }

class RecommendTest {
    @Test
    fun rowsSkipLibraryHiddenAndRepeats() {
        val rows = rows(hidden = setOf(21))
        val works = rows.flatMap { row -> row.books.map { it.work } }
        val personal = rows.takeWhile { it.kind != RowKind.Popular }
            .flatMap { row -> row.books.map { it.work } }
        assertTrue(rows.any { it.kind == RowKind.Because })
        assertTrue(works.none { it in LIBRARY + 21 })
        assertEquals(personal.distinct(), personal)
    }

    @Test
    fun readersKeepPopularAndStarterRowsWithoutTheirBooks() {
        val rows = recommender.rows(listOf(Saved(40, Shelf.Read, 0)), seed = 7, size = 4)
        val popular = rows.first { it.kind == RowKind.Popular }.books.map { it.work }
        assertTrue(popular.size > 1 && 40 !in popular)
        assertTrue(rows.any { it.kind == RowKind.Starters })
    }

    @Test
    fun popularRowForNewReadersSkipsHidden() {
        val popular = recommender.rows(emptyList()).first().books.map { it.work }
        val hidden = popular.take(2).toSet()
        val rows = recommender.rows(emptyList(), hidden = hidden)
        assertEquals(RowKind.Popular, rows.first().kind)
        assertTrue(rows.flatMap { it.books }.none { it.work in hidden })
    }

    @Test
    fun newReadersGetSeriesStartersAndGenreRows() {
        val rows = recommender.rows(emptyList(), size = 4)
        val starters = rows.first { it.kind == RowKind.Starters }.books.map { it.work }
        assertTrue(starters.containsAll(listOf(1, 11)))
        assertTrue(starters.none { it in listOf(2, 3, 12) })
        val genres = rows.filter { it.kind == RowKind.Genre }.map { it.tag?.slug }
        assertEquals("fiction", genres.first())
    }

    @Test
    fun showAllStartersListsOnlySeriesOpeners() {
        val starters = recommender.starters(40).map { it.work }
        assertTrue(starters.containsAll(listOf(1, 11)))
        assertTrue(starters.none { it in listOf(2, 3, 12) })
    }

    @Test
    fun seriesRowOffersNextUnreadVolume() {
        fun series(hidden: Set<Int>) =
            rows(hidden).works().first { it.first == RowKind.Series }.second
        assertEquals(listOf(2, 12, 3), series(emptySet()))
        assertEquals(listOf(3, 12), series(setOf(2)))
    }

    @Test
    fun seriesRowShowsFollowingVolumesForSingleBook() {
        val rows = recommender.rows(listOf(Saved(1, Shelf.Reading, 0)), seed = 7)
        val series = rows.works().first { it.first == RowKind.Series }.second
        assertEquals(listOf(2, 3), series)
    }

    @Test
    fun sameSeedSameRows() {
        assertEquals(rows().works(), rows().works())
        val book = shelfCatalogue.book(20)!!
        val seed = RecommendSeed.Work(book)
        val similar = recommender.recommended(seed).map { it.work }
        assertEquals(similar, recommender.recommended(seed).map { it.work })
        assertTrue(similar.isNotEmpty() && 20 !in similar)
    }
}

class FictionRuleTest {
    @Test
    fun untaggedCountsAsFiction() {
        assertTrue(isFiction(emptySet()))
        assertTrue(isFiction(setOf("fantasy")))
        assertTrue(isFiction(setOf("fiction", "nonfiction")))
    }

    @Test
    fun nonfictionTagCountsAsNonfiction() {
        assertTrue(!isFiction(setOf("nonfiction", "history")))
    }
}
