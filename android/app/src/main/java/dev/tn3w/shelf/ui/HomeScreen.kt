package dev.tn3w.shelf.ui

import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.*
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.tn3w.shelf.Navigator
import dev.tn3w.shelf.R
import dev.tn3w.shelf.ShelfApp
import dev.tn3w.shelf.SimilarKind
import dev.tn3w.shelf.SimilarRoute
import dev.tn3w.shelf.data.*
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import java.time.LocalDate
import java.time.format.TextStyle

private val Flame = Color(0xFFF08A1C)
private val HeroHeight = 196.dp
private val PairedWidth = 840.dp

class HomeViewModel(app: ShelfApp) : ShelfViewModel(app) {
    val rows = combine(loaded.filterNotNull(), library.saved, library.dismissed, ::Triple)
        .map { (current, saved, dismissed) ->
            current.recommender.rows(saved, session, dismissed)
        }
        .asState()
    val missing = catalogueState { catalogue.workCount == 0 }
    val wrapped = combine(library.saved, library.activity, dates()) { saved, pages, day ->
        wrappedYear(day)?.let { recapOf(it, saved, pages) }?.takeIf { it.showsRecap(day) }
    }.asState()
    val habit = library.habit.asState()
    val progress = library.progress.asState()
}

@Composable
fun HomeScreen(navigator: Navigator) {
    val viewModel = shelfViewModel(create = ::HomeViewModel)
    val library = viewModel.library
    val saved by viewModel.saved.collectAsStateWithLifecycle()
    val progress by viewModel.progress.collectAsStateWithLifecycle()
    val habit by viewModel.habit.collectAsStateWithLifecycle()
    val settings = loadedSettings() ?: Settings()
    val scope = rememberCoroutineScope()
    val rows by viewModel.rows.collectAsStateWithLifecycle()
    val missing by viewModel.missing.collectAsStateWithLifecycle()
    val wrapped by viewModel.wrapped.collectAsStateWithLifecycle()
    val reading = saved.orEmpty().filter { it.shelf == Shelf.Reading }
    val want = saved.orEmpty().filter { it.shelf == Shelf.Want }.map { it.toBook() }
    val homeRows = rows.orEmpty()
    fun resume(entry: Saved) = scope.launch {
        val listening = library.isListening(entry.work)
        if (library.hasFile(progress?.get(entry.work)) || listening) {
            return@launch navigator.reader(entry.work, listen = listening)
        }
        navigator.book(entry.toBook(), "continue")
    }

    LazyColumn(contentPadding = screenInsets()) {
        item { HomeTitle(navigator) }
        val streak = habit?.takeIf { settings.dailyGoal > 0 }
        val recap = wrapped
        item {
            val continued: (@Composable (Dp) -> Unit)? = { spacing ->
                ContinueReading(reading, progress.orEmpty(), spacing, ::resume)
            }
            val summary: (@Composable (Modifier) -> Unit)? = when {
                recap != null -> { modifier ->
                    WrappedBanner(recap, { navigator.wrapped(recap.year) }, modifier) {
                        streak?.let { RecapStreak(it, navigator::stats) }
                    }
                }

                streak != null -> { modifier ->
                    HabitCard(streak, modifier, navigator::stats)
                }

                else -> null
            }
            HeroCards(continued.takeIf { reading.isNotEmpty() }, summary)
        }
        if (want.isNotEmpty()) {
            item {
                BookSection(
                    stringResource(R.string.want_to_read), want, "want", navigator::book,
                    onMore = { navigator.library(Shelf.Want) }, curated = false,
                )
            }
        }
        if (missing == true) {
            item { NoCatalogue { navigator.settings(SettingsPage.Catalogue) } }
            return@LazyColumn
        }
        items(homeRows, key = { it.key }) { row ->
            val more = rowMore(row, navigator)
            BookSection(rowTitle(row), row.books, row.key, navigator::book, onMore = more)
        }
    }
}

@Composable
private fun HomeTitle(navigator: Navigator) {
    Row(
        Modifier.fillMaxWidth()
            .padding(start = ScreenPadding, end = 10.dp, top = 28.dp, bottom = 18.dp),
        verticalAlignment = Alignment.Bottom,
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Eyebrow(dateLabel(LocalDate.now()))
            Text(stringResource(R.string.home), style = Look.type.display)
        }
        IconAction(
            Icons.Rounded.Tune, stringResource(R.string.settings),
            tint = Look.colors.soft,
        ) { navigator.settings() }
    }
}

@Composable
private fun HeroCards(
    continued: (@Composable (Dp) -> Unit)?,
    summary: (@Composable (Modifier) -> Unit)?,
) = BoxWithConstraints {
    if (continued == null || summary == null || maxWidth < PairedWidth) {
        Column(Modifier.readable(), Arrangement.spacedBy(16.dp)) {
            continued?.invoke(12.dp)
            summary?.invoke(Modifier)
        }
        return@BoxWithConstraints
    }
    Row(horizontalArrangement = Arrangement.spacedBy(16.dp - ScreenPadding * 2)) {
        Box(Modifier.weight(1f)) { continued(ScreenPadding * 2) }
        Box(Modifier.weight(1f)) { summary(Modifier.height(HeroHeight)) }
    }
}

@Composable
private fun ContinueReading(
    reading: List<Saved>,
    progress: Map<Int, Progress>,
    spacing: Dp,
    onOpen: (Saved) -> Unit,
) {
    val pager = rememberPagerState { reading.size }
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        HorizontalPager(
            pager,
            contentPadding = PaddingValues(horizontal = ScreenPadding),
            pageSpacing = spacing,
            key = { reading[it].work },
        ) { page ->
            val entry = reading[page]
            ContinueCard(entry.toBook(), progress[entry.work]?.fraction) { onOpen(entry) }
        }
        if (reading.size > 1) PageDots(reading.size, pager.currentPage)
    }
}

@Composable
private fun PageDots(count: Int, current: Int) {
    Row(
        Modifier.padding(top = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        repeat(count) { Dot(it == current, 6.dp) }
    }
}

@Composable
private fun ContinueCard(book: Book, progress: Float?, onOpen: () -> Unit) {
    CoverTheme(coverTone(book)) {
        val colors = Look.colors
        val backdrop = Brush.linearGradient(listOf(colors.glow, colors.raised))
        Row(
            Modifier.fillMaxWidth()
                .height(HeroHeight)
                .surface()
                .background(backdrop)
                .clickable(onClick = onOpen)
                .padding(18.dp),
            horizontalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            BookCover(book, modifier = Modifier.fillMaxHeight(), lift = 14.dp)
            Column(Modifier.fillMaxHeight()) {
                Eyebrow(stringResource(R.string.continue_reading), color = colors.accent)
                Column(Modifier.weight(1f).padding(top = 8.dp)) {
                    Text(
                        book.title,
                        Modifier.weight(1f, fill = false),
                        style = Look.type.heading,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        book.author,
                        Modifier.padding(top = 2.dp),
                        colors.soft,
                        style = Look.type.note,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                val label = progress?.let {
                    stringResource(R.string.percent_read, (it * 100).toInt())
                } ?: stringResource(R.string.import_to_start)
                Text(label, Modifier.padding(vertical = 8.dp), style = Look.type.label)
                Meter(progress ?: 0f)
            }
        }
    }
}

@Composable
private fun rowTitle(row: HomeRow) = when (row.kind) {
    RowKind.Series -> stringResource(R.string.next_in_series)

    RowKind.Author -> stringResource(R.string.more_by, row.author?.name.orEmpty())

    RowKind.Popular -> stringResource(R.string.popular)

    RowKind.Starters -> stringResource(R.string.start_a_series)

    RowKind.Genre -> stringResource(R.string.popular_in, row.tag?.label.orEmpty())

    RowKind.Because ->
        row.sources.firstOrNull()?.let {
            stringResource(R.string.because_you_read, mainTitle(it.title))
        } ?: stringResource(R.string.for_you)
}

private fun rowMore(row: HomeRow, navigator: Navigator): (() -> Unit)? = when {
    row.kind == RowKind.Because && row.sources.isNotEmpty() -> {
        val route = SimilarRoute(SimilarKind.Books, row.sources.map { it.work })
        ({ navigator.similar(route) })
    }

    row.kind == RowKind.Author && row.author != null -> ({ navigator.author(row.author) })

    row.tag != null -> ({ navigator.tag(row.tag.id) })

    row.kind == RowKind.Popular -> ({ navigator.top(starters = false) })

    row.kind == RowKind.Starters -> ({ navigator.top(starters = true) })

    else -> null
}

@Composable
private fun HabitCard(habit: Habit, modifier: Modifier, onOpen: () -> Unit) {
    Column(
        modifier.fillMaxWidth()
            .padding(horizontal = ScreenPadding)
            .surface()
            .clickable(onClick = onOpen)
            .padding(18.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
    ) {
        StreakHeader(habit)
        WeekRow(habit)
    }
}

@Composable
private fun StreakHeader(habit: Habit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        StreakFlame(habit)
        Column(Modifier.padding(start = 12.dp).weight(1f)) {
            StreakCount(habit.streak)
            Hint(habitMessage(habit))
        }
        Icon(
            Icons.AutoMirrored.Rounded.KeyboardArrowRight,
            contentDescription = stringResource(R.string.stats),
            tint = Look.colors.faint,
        )
    }
}

@Composable
private fun RecapStreak(habit: Habit, onOpen: () -> Unit) {
    Row(
        Modifier.fillMaxWidth()
            .padding(top = 12.dp)
            .clip(CircleShape)
            .clickable(onClick = onOpen)
            .padding(vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Rounded.LocalFireDepartment, null, Modifier.size(18.dp), flame())
        Text(
            pluralStringResource(R.plurals.day_streak, habit.streak, habit.streak),
            Modifier.weight(1f),
            style = Look.type.label,
        )
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            habit.week.forEach { Dot(it >= habit.goal, 7.dp, flame()) }
        }
    }
}

@Composable
private fun flame() = if (Look.colors.plain) Look.colors.ink else Flame

@Composable
private fun habitMessage(habit: Habit) = when {
    habit.done -> stringResource(R.string.goal_reached)

    habit.today > 0 -> {
        val left = habit.goal - habit.today
        pluralStringResource(R.plurals.pages_left, left, left)
    }

    habit.streak > 0 ->
        pluralStringResource(R.plurals.keep_streak, habit.goal, habit.goal)

    else -> pluralStringResource(R.plurals.start_streak, habit.goal, habit.goal)
}

@Composable
private fun rememberFlamePulse() = rememberInfiniteTransition().animateFloat(
    initialValue = 1f,
    targetValue = 1.12f,
    animationSpec = infiniteRepeatable(tween(900), RepeatMode.Reverse),
).value

@Composable
private fun StreakFlame(habit: Habit) {
    val pulsing = habit.done && !LocalReducedMotion.current
    val pulse = if (pulsing) rememberFlamePulse() else 1f
    val lit = habit.done || habit.streak > 0
    val tint by animateColorAsState(if (lit) flame() else Look.colors.faint)
    Icon(
        Icons.Rounded.LocalFireDepartment,
        contentDescription = null,
        tint = tint,
        modifier = Modifier.size(40.dp).scale(pulse),
    )
}

@Composable
private fun StreakCount(streak: Int) {
    AnimatedContent(
        streak,
        transitionSpec = {
            slideInVertically { it } togetherWith slideOutVertically { -it }
        },
    ) { value ->
        val label = pluralStringResource(R.plurals.day_streak, value, value)
        Text(label, style = Look.type.heading)
    }
}

@Composable
private fun WeekRow(habit: Habit) {
    val locale = LocalConfiguration.current.locales[0]
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        habit.week.forEachIndexed { index, pages ->
            val day = habit.day.minusDays((6 - index).toLong())
            DayDot(
                label = day.dayOfWeek.getDisplayName(TextStyle.NARROW, locale),
                done = pages >= habit.goal,
                isToday = index == 6,
            )
        }
    }
}

@Composable
private fun DayDot(label: String, done: Boolean, isToday: Boolean) {
    val colors = Look.colors
    val scale by animateFloatAsState(
        if (done) 1f else 0f, spring(dampingRatio = Spring.DampingRatioMediumBouncy),
    )
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Eyebrow(label, color = if (isToday) colors.ink else colors.faint)
        Box(
            Modifier.size(28.dp)
                .background(colors.sunken, CircleShape)
                .border(1.5.dp, if (isToday) colors.ink else colors.line, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                Modifier.fillMaxSize().scale(scale).background(flame(), CircleShape),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.Rounded.Check, null, Modifier.size(16.dp), colors.paper) }
        }
    }
}
