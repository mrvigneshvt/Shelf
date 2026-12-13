package dev.tn3w.shelf.data

import androidx.annotation.StringRes
import dev.tn3w.shelf.R
import java.time.DayOfWeek
import java.time.Instant
import java.time.LocalDate
import java.time.Month
import java.time.YearMonth
import java.time.ZoneId
import java.time.temporal.ChronoUnit
import java.time.temporal.TemporalAdjusters
import kotlin.math.ceil

private const val PAGES_PER_HOUR = 40
private const val SECONDS_PER_PAGE = 3600 / PAGES_PER_HOUR
private const val MAX_HEARD_STEP = 5
private const val MARATHON_DAYS = 21
private const val EXPLORER_GENRES = 5
private const val DEVOTED_BOOKS = 3
private const val DAYS_PER_WEEK = 7
const val ACTIVITY_LEVELS = 4
private val WEEKEND = setOf(DayOfWeek.SATURDAY, DayOfWeek.SUNDAY)

fun heardSeconds(before: Int, after: Int) =
    (after - before).takeIf { it in 1..MAX_HEARD_STEP } ?: 0

fun pagesHeard(seconds: Int) = seconds / SECONDS_PER_PAGE

fun secondsOfPages(pages: Int) = pages * SECONDS_PER_PAGE

enum class ReaderType(@StringRes val title: Int, @StringRes val description: Int) {
    Marathoner(R.string.type_marathoner, R.string.type_marathoner_text),
    Explorer(R.string.type_explorer, R.string.type_explorer_text),
    Devotee(R.string.type_devotee, R.string.type_devotee_text),
    Weekender(R.string.type_weekender, R.string.type_weekender_text),
    Bookworm(R.string.type_bookworm, R.string.type_bookworm_text),
}

data class MonthStats(
    val month: YearMonth,
    val pages: Int,
    val books: List<Saved>,
    val genres: List<Tag>,
    val reading: List<Saved> = emptyList(),
) {
    val allBooks
        get() = books + reading
}

data class GenreStats(val tag: Tag, val books: List<Saved>)

data class Recap(
    val year: Int,
    val months: List<MonthStats>,
    val genres: List<GenreStats>,
    val days: Map<LocalDate, Int>,
    val reading: List<Saved> = emptyList(),
) {
    val pages
        get() = months.sumOf { it.pages }
    val books
        get() = months.flatMap { it.books }
    val allBooks
        get() = books + reading
    val isEmpty
        get() = pages == 0 && allBooks.isEmpty()
    val readingDays
        get() = days.size
    val longestStreak
        get() = longestStreak(days.keys)
    val hours
        get() = (pages + PAGES_PER_HOUR / 2) / PAGES_PER_HOUR
    val bestMonth
        get() = months.filter { it.pages > 0 }.maxByOrNull { it.pages }
    val bestDay
        get() = days.entries.maxByOrNull { it.value }?.toPair()
    val authorBooks
        get() = books
            .filter { it.author.isNotBlank() }
            .groupBy { it.author }
            .values
            .filter { it.size > 1 }
            .maxByOrNull { it.size }
            .orEmpty()
    val topAuthor
        get() = authorBooks.firstOrNull()?.author
    val averageRating
        get() = books.map { it.rating }.filter { it > 0 }.ifEmpty { null }?.average()
    val readerType
        get() = when {
            longestStreak >= MARATHON_DAYS -> ReaderType.Marathoner
            genres.size >= EXPLORER_GENRES -> ReaderType.Explorer
            authorBooks.size >= DEVOTED_BOOKS -> ReaderType.Devotee
            weekendShare() > 0.5 -> ReaderType.Weekender
            else -> ReaderType.Bookworm
        }

    private fun weekendShare(): Double {
        if (pages == 0) return 0.0
        val weekend = days.filterKeys { it.dayOfWeek in WEEKEND }.values.sum()
        return weekend.toDouble() / pages
    }
}

data class Challenge(val goal: Int, val read: Int, val expected: Int) {
    val done
        get() = read >= goal
    val lead
        get() = read - expected
    val fraction
        get() = read.toFloat() / goal
}

fun challengeOf(goal: Int, read: Int, today: LocalDate = LocalDate.now()): Challenge? {
    if (goal <= 0) return null
    return Challenge(goal, read, goal * today.dayOfYear / today.lengthOfYear())
}

fun wrappedYear(today: LocalDate) = when (today.month) {
    Month.DECEMBER -> today.year
    Month.JANUARY -> today.year - 1
    else -> null
}

private fun dayOf(millis: Long, zone: ZoneId) =
    millis.takeIf { it > 0 }?.let { Instant.ofEpochMilli(it).atZone(zone).toLocalDate() }

fun millisOf(day: LocalDate, zone: ZoneId = ZoneId.systemDefault()) =
    day.atStartOfDay(zone).toInstant().toEpochMilli()

fun Saved.finishedOn(zone: ZoneId = ZoneId.systemDefault()) =
    if (shelf == Shelf.Read) dayOf(finishedAt, zone) else null

fun Saved.startedOn(zone: ZoneId = ZoneId.systemDefault()) =
    if (shelf == Shelf.Want) null else dayOf(started, zone)

fun Saved.lentDay(zone: ZoneId = ZoneId.systemDefault()) = dayOf(lentOn, zone)

fun Saved.daysToFinish(zone: ZoneId = ZoneId.systemDefault()): Int? {
    val start = startedOn(zone) ?: return null
    val end = finishedOn(zone) ?: return null
    return ChronoUnit.DAYS.between(start, end).toInt().coerceAtLeast(0) + 1
}

private fun readingDays(activity: Map<String, Int>) = activity
    .filterValues { it > 0 }
    .mapNotNull { (day, pages) ->
        runCatching { LocalDate.parse(day) to pages }.getOrNull()
    }
    .toMap()

fun statsYears(
    entries: List<Saved>,
    activity: Map<String, Int>,
    today: LocalDate = LocalDate.now(),
    zone: ZoneId = ZoneId.systemDefault(),
): List<Int> {
    val finished = entries.flatMap { it.reads() }.mapNotNull { it.finishedOn(zone)?.year }
    val read = readingDays(activity).keys.map { it.year }
    return (finished + read + today.year)
        .filter { it <= today.year }
        .distinct()
        .sortedDescending()
}

internal fun longestStreak(days: Collection<LocalDate>): Int {
    var longest = 0
    var current = 0
    var previous: LocalDate? = null
    days.sorted().forEach { day ->
        current = if (previous?.plusDays(1) == day) current + 1 else 1
        longest = maxOf(longest, current)
        previous = day
    }
    return longest
}

private fun genresOf(books: List<Saved>, genresOf: (Int) -> List<Tag>) = books
    .flatMap { book -> genresOf(book.work).map { it to book } }
    .groupBy({ it.first }, { it.second })
    .map { (tag, books) -> GenreStats(tag, books) }
    .sortedByDescending { it.books.size }

fun activityLevels(days: Map<LocalDate, Int>): Map<LocalDate, Int> {
    val ranked = days.values.sorted()
    return days.mapValues { (_, pages) ->
        val rank = ranked.indexOfLast { it == pages }
        ceil((rank + 1f) * ACTIVITY_LEVELS / ranked.size).toInt()
    }
}

fun calendarWeeks(
    year: Int,
    firstDayOfWeek: DayOfWeek,
    today: LocalDate = LocalDate.now(),
): List<List<LocalDate?>> {
    val start = LocalDate.of(year, Month.JANUARY, 1)
    val end = minOf(LocalDate.of(year, Month.DECEMBER, 31), today)
    val firstWeek = start.with(TemporalAdjusters.previousOrSame(firstDayOfWeek))
    return generateSequence(firstWeek) { it.plusWeeks(1) }
        .takeWhile { it <= end }
        .map { week -> List(DAYS_PER_WEEK) { week.plusDays(it.toLong()) } }
        .map { week -> week.map { day -> day.takeIf { it in start..end } } }
        .toList()
}

fun recapOf(
    year: Int,
    entries: List<Saved>,
    activity: Map<String, Int>,
    genresOf: (Int) -> List<Tag> = { emptyList() },
    zone: ZoneId = ZoneId.systemDefault(),
): Recap {
    val finished = entries
        .flatMap { it.reads() }
        .filter { it.finishedOn(zone)?.year == year }
        .sortedBy { it.finishedAt }
    val reading = entries
        .filter { it.shelf == Shelf.Reading }
        .filter { book -> book.startedOn(zone)?.let { it.year <= year } == true }
        .sortedBy { it.started }
    val days = readingDays(activity).filterKeys { it.year == year }
    val months = Month.entries.map { month ->
        val current = YearMonth.of(year, month)
        val books = finished.filter { YearMonth.from(it.finishedOn(zone)) == current }
        MonthStats(
            current,
            days.filterKeys { YearMonth.from(it) == current }.values.sum(),
            books,
            genresOf(books, genresOf).map { it.tag },
            reading.filter { YearMonth.from(it.startedOn(zone)) == current },
        )
    }
    return Recap(year, months, genresOf(finished, genresOf), days, reading)
}
