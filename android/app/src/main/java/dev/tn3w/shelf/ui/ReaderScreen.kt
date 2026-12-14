package dev.tn3w.shelf.ui

import android.Manifest.permission.POST_NOTIFICATIONS
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.icu.text.MeasureFormat
import android.icu.util.Measure
import android.icu.util.MeasureUnit
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.speech.tts.TextToSpeech
import android.view.Window
import android.view.WindowManager.LayoutParams.BRIGHTNESS_OVERRIDE_NONE
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.activity.result.contract.ActivityResultContracts.OpenDocument
import androidx.activity.result.contract.ActivityResultContracts.RequestPermission
import androidx.annotation.StringRes
import androidx.compose.animation.*
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.ScrollScope
import androidx.compose.foundation.gestures.ScrollableDefaults
import androidx.compose.foundation.gestures.TargetedFlingBehavior
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.rememberTransformableState
import androidx.compose.foundation.gestures.transformable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.pager.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.Toc
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.automirrored.rounded.VolumeUp
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.*
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.key.*
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.*
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.*
import androidx.compose.ui.text.intl.LocaleList
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import coil3.compose.AsyncImage
import coil3.compose.LocalPlatformContext
import coil3.request.ImageRequest
import dev.tn3w.shelf.Narration
import dev.tn3w.shelf.Navigator
import dev.tn3w.shelf.R
import dev.tn3w.shelf.ShelfApp
import dev.tn3w.shelf.Source
import dev.tn3w.shelf.data.*
import dev.tn3w.shelf.sourceOf
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import java.util.Locale
import kotlin.math.roundToInt
import android.provider.Settings.System as SystemSettings

private val PAGE_PADDING = 28.dp
private val READER_BAR = 72.dp
private val PARAGRAPH_INDENT = 1.5.em
private val HEADING_SCALE = mapOf(1 to 1.6f, 2 to 1.4f, 3 to 1.25f, 4 to 1.1f)
private const val HEADING_LEADING = 1.3f
private val HeadingLines =
    LineHeightStyle(LineHeightStyle.Alignment.Center, LineHeightStyle.Trim.None)
private const val SEARCH_DELAY = 250L
private const val TURN_DELAY = 600L
private const val SPOKEN_ALPHA = 0.22f
private const val NOTE = "note"
private val SEARCH_MATCH = Color(0x669575CD)

private data class TextPage(
    val section: Int,
    val start: Int,
    val text: AnnotatedString = AnnotatedString(""),
    val image: String? = null,
    val continued: Boolean = false,
)

private data class Hits(val query: String = "", val matches: List<Match> = emptyList())

private sealed interface Opened {
    data class Ready(val progress: Progress, val document: Document) : Opened

    data object Failed : Opened
}

private class ReaderViewModel(app: ShelfApp, val work: Int, listen: Boolean) :
    ShelfViewModel(app) {
    private val opening = app.scope.async(Dispatchers.IO) {
        runSuspendCatching {
            val progress = checkNotNull(library.progressOf(work))
            Opened.Ready(progress, openDocument(library.bookFile(progress.file)))
        }.getOrDefault(Opened.Failed)
    }
    val opened = flow { emit(opening.await()) }
        .stateIn(viewModelScope, SharingStarted.Eagerly, null)
    var chrome by mutableStateOf(false)
    var showChapters by mutableStateOf(false)
    var showSearch by mutableStateOf(false)
    var listenOpen by mutableStateOf(listen)
    var starting by mutableStateOf(false)
        private set
    private var resumeAudio = listen
    val narrator = app.narrator
    val audiobooks = app.audiobooks
    val hasAudio = library.audiobooks.map { work in it }
        .stateIn(viewModelScope, SharingStarted.Eagerly, false)
    var query by mutableStateOf("")
    var pace by mutableStateOf(Pace())
        private set
    private var settledAt = 0L

    @OptIn(FlowPreview::class, ExperimentalCoroutinesApi::class)
    val hits = snapshotFlow { query.trim() }
        .debounce { if (it.length < MIN_QUERY) 0 else SEARCH_DELAY }
        .distinctUntilChanged()
        .mapLatest { needle ->
            val document = (opening.await() as? Opened.Ready)?.document
            Hits(needle, (document as? TextDocument)?.find(needle).orEmpty())
        }
        .flowOn(Dispatchers.Default)
        .stateIn(viewModelScope, SharingStarted.Eagerly, Hits())

    val bookmarks = library.bookmarks.map { it[work].orEmpty() }
        .stateIn(viewModelScope, SharingStarted.Eagerly, emptyList())

    val stored = library.progress.map { it[work] }
        .stateIn(viewModelScope, SharingStarted.Eagerly, null)

    fun toggleBookmark(onPage: List<Bookmark>, create: () -> Bookmark) = detached {
        library.changeBookmarks(work) { marks ->
            if (onPage.isEmpty()) marks + create() else marks - onPage.toSet()
        }
    }

    fun removeBookmark(bookmark: Bookmark) = detached {
        library.changeBookmarks(work) { it - bookmark }
    }

    val highlights = library.highlights.map { it[work].orEmpty() }
        .stateIn(viewModelScope, SharingStarted.Eagerly, emptyList())
    var editing by mutableStateOf<Editing?>(null)
    var removed by mutableStateOf<Highlight?>(null)
    var defining by mutableStateOf<String?>(null)
    var footnote by mutableStateOf<String?>(null)

    suspend fun define(word: String, language: String) = withContext(Dispatchers.IO) {
        runCatching { app.define(word, language) }.getOrNull()
    }

    fun addHighlight(highlight: Highlight) = detached {
        library.changeHighlights(work) { it + highlight }
    }

    fun updateHighlight(highlight: Highlight) = detached {
        library.changeHighlights(work) { marks ->
            marks.map { if (it.created == highlight.created) highlight else it }
        }
    }

    fun removeHighlight(highlight: Highlight) {
        editing = null
        removed = highlight
        detached {
            library.changeHighlights(work) { marks ->
                marks.filter { it.created != highlight.created }
            }
        }
    }

    fun restoreHighlight() {
        removed?.let(::addHighlight)
        removed = null
    }

    fun exportNotes(uri: Uri, format: NotesFormat) = detached {
        val saved = library.exportNotes(uri, format, work)
        val message = if (saved) R.string.notes_exported else R.string.export_failed
        withContext(Dispatchers.Main) { toast(message) }
    }

    fun copy(text: String) {
        val clipboard = app.getSystemService(ClipboardManager::class.java)
        clipboard.setPrimaryClip(ClipData.newPlainText(text, text))
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) toast(R.string.copied)
    }

    private fun toast(@StringRes message: Int) =
        Toast.makeText(app, message, Toast.LENGTH_SHORT).show()

    fun listen(title: String, build: suspend () -> Source?) {
        viewModelScope.launch {
            starting = true
            start(title, build)
            starting = false
        }
    }

    private suspend fun start(title: String, build: suspend () -> Source?) {
        if (audiobooks.open(work, title)) return audiobooks.play()
        val current = narrator.state.value
        if (current.work == work && current.busy) return
        val source = withContext(Dispatchers.Default) { build() }
            ?: return toast(R.string.no_text)
        narrator.open(work, title, source)
        narrator.play()
    }

    fun importText(book: Book, uri: Uri) = detached {
        app.open(work.takeIf { library.importBook(book, uri) })
    }

    fun closeSearch() {
        showSearch = false
        query = ""
    }

    private fun isHeard() = listOf(narrator, audiobooks)
        .map { it.state.value }
        .any { it.work == work && it.busy }

    fun shouldResumeAudio(): Boolean {
        val resume = resumeAudio && !isHeard()
        resumeAudio = false
        return resume
    }

    fun save(progress: Progress, pagesRead: Int) {
        detached {
            library.saveProgress(work, progress, pagesRead)
            if (pagesRead > 0) library.startReading(work)
            if (pagesRead > 0 && !isHeard()) {
                library.switchListening(from = work, to = null)
                library.syncAudioTo(work, progress)
            }
        }
    }

    fun settle(forward: Boolean) {
        val now = SystemClock.elapsedRealtime()
        if (forward && settledAt > 0) pace = pace.turned((now - settledAt) / 1000)
        settledAt = now
    }

    fun changeFont(change: Float) {
        pace = Pace()
        updateSettings {
            it.copy(fontScale = (it.fontScale + change).coerceIn(FONT_SCALES))
        }
    }

    fun saveBrightness(brightness: Float) = updateSettings {
        it.copy(readerBrightness = brightness)
    }

    override fun onCleared() {
        app.scope.launch(Dispatchers.IO) {
            (opening.await() as? Opened.Ready)?.document?.close()
        }
    }
}

@Composable
private fun readerViewModel(work: Int, listen: Boolean) =
    shelfViewModel { ReaderViewModel(it, work, listen) }

@Immutable
private data class ReaderState(
    val viewModel: ReaderViewModel,
    val title: String,
    val author: String,
    val book: Book?,
    val navigator: Navigator,
    val onFontScale: ((Float) -> Unit)?,
    val volumeKeys: Boolean,
    val scroll: Boolean,
)

private fun ReaderState.language(settings: Settings) =
    book?.language?.ifEmpty { null } ?: viewModel.bookLanguage(settings)

@Composable
fun readerFontFamily(font: ReaderFont): FontFamily {
    val app = LocalContext.current.applicationContext as ShelfApp
    val installed by app.models.installed.collectAsStateWithLifecycle()
    val own by app.fonts.own.collectAsStateWithLifecycle()
    return remember(font, installed, own) { app.fonts.familyOf(font) }
}

fun readerStyle(
    settings: Settings,
    color: Color,
    family: FontFamily,
    language: String = "",
) = TextStyle(
    fontFamily = family,
    fontSize = (19 * settings.fontScale).sp,
    lineHeight = settings.lineSpacing.em,
    lineHeightStyle = LineHeightStyle(
        LineHeightStyle.Alignment.Proportional,
        LineHeightStyle.Trim.None,
    ),
    textAlign = if (settings.justify) TextAlign.Justify else TextAlign.Start,
    color = color,
    lineBreak = LineBreak.Paragraph,
    hyphens = if (settings.hyphenate) Hyphens.Auto else Hyphens.None,
    localeList = language.ifEmpty { null }?.let(::LocaleList),
)

private fun pageStep(key: Key, volumeKeys: Boolean, rightToLeft: Boolean) = when (key) {
    Key.PageDown -> 1
    Key.PageUp -> -1
    Key.DirectionRight -> if (rightToLeft) -1 else 1
    Key.DirectionLeft -> if (rightToLeft) 1 else -1
    Key.VolumeDown -> if (volumeKeys) 1 else null
    Key.VolumeUp -> if (volumeKeys) -1 else null
    else -> null
}

private const val MAX_TURN = 3
private val PAGINATION = Dispatchers.Default.limitedParallelism(4)
private val MAX_LINE_WIDTH = 640.dp

internal fun sideMargin(width: Dp, margin: Dp) =
    maxOf(margin, (width - MAX_LINE_WIDTH) / 2)

private const val MIN_BRIGHTNESS = 0.05f
private const val MAX_LEVEL = 255

internal fun swipedBrightness(current: Float, dragged: Float, height: Int) =
    (current - dragged / height).coerceIn(MIN_BRIGHTNESS, 1f)

internal fun newPagesRead(previous: Int, settled: Int, furthest: Int) =
    if (settled - previous in 1..MAX_TURN) {
        (settled - maxOf(previous, furthest)).coerceAtLeast(0)
    } else {
        0
    }

internal fun handPagesRead(previous: Int, settled: Int, furthest: Int, spoken: Int?) =
    if (settled == spoken) null else newPagesRead(previous, settled, furthest)

private const val MIN_PAGE_SECONDS = 2L
private const val MAX_PAGE_SECONDS = 600L
private const val PACE_PAGES = 3

data class Pace(val seconds: Long = 0, val pages: Int = 0) {
    fun turned(elapsed: Long) = if (elapsed in MIN_PAGE_SECONDS..MAX_PAGE_SECONDS) {
        Pace(seconds + elapsed, pages + 1)
    } else {
        this
    }

    fun secondsFor(pagesLeft: Int) =
        if (pages < PACE_PAGES) null else seconds * pagesLeft / pages
}

internal data class Jump(val from: Int, val to: Int)

internal fun Jump?.then(from: Int, to: Int) = when {
    from == to -> this
    this?.to == from -> Jump(this.from, to)
    else -> Jump(from, to)
}

internal fun chapterEnd(starts: List<Int>, page: Int, count: Int) =
    starts.filter { it > page }.minOrNull() ?: count

internal fun duration(seconds: Long, locale: Locale): String {
    val minutes = maxOf(1, (seconds + 30) / 60)
    val measures = listOfNotNull(
        Measure(minutes / 60, MeasureUnit.HOUR).takeIf { minutes >= 60 },
        Measure(minutes % 60, MeasureUnit.MINUTE).takeIf { minutes % 60 > 0 },
    )
    return MeasureFormat.getInstance(locale, MeasureFormat.FormatWidth.SHORT)
        .formatMeasures(*measures.toTypedArray())
}

@Composable
private fun timeLeft(
    pace: Pace,
    chapters: List<Pair<String, Int>>,
    page: Int,
    count: Int,
): String? {
    val book = pace.secondsFor(count - page) ?: return null
    val locale = LocalConfiguration.current.locales[0]
    val bookLeft = stringResource(R.string.book_time_left, duration(book, locale))
    if (chapters.isEmpty()) return bookLeft
    val end = chapterEnd(chapters.map { it.second }, page, count)
    val chapter = pace.secondsFor(end - page) ?: return bookLeft
    return stringResource(R.string.chapter_time_left, duration(chapter, locale)) +
        " · " + bookLeft
}

@Composable
fun ReaderScreen(work: Int, listen: Boolean, navigator: Navigator) {
    val viewModel = readerViewModel(work, listen)
    val settings = loadedSettings() ?: Settings()
    val saved by viewModel.library.saved.collectAsStateWithLifecycle(emptyList())
    val entry = saved.firstOrNull { it.work == work }
    val title = entry?.title.orEmpty()
    val author = entry?.author.orEmpty()
    val opened by viewModel.opened.collectAsStateWithLifecycle()
    val view = LocalView.current
    DisposableEffect(settings.keepScreenOn) {
        view.keepScreenOn = settings.keepScreenOn
        onDispose { view.keepScreenOn = false }
    }

    val book = remember(entry) { entry?.toBook() }
    val volumeKeys = settings.volumeKeys
    val scroll = settings.scrollPages
    val state = remember(viewModel, book, navigator, volumeKeys, scroll) {
        val font = viewModel::changeFont
        ReaderState(viewModel, title, author, book, navigator, font, volumeKeys, scroll)
    }
    val page = Look.colors.page(settings.pageColor)
    Palette(page) {
        Box(Modifier.fillMaxSize().background(page.paper)) {
            BrightnessSwipe(
                settings.brightnessSwipe,
                swipe = !settings.scrollPages,
                settings.readerBrightness,
                viewModel::saveBrightness,
            ) {
                when (val current = opened) {
                    null -> Loading()
                    Opened.Failed -> AudioReader(state)
                    is Opened.Ready -> OpenedReader(state, current, settings)
                }
            }
        }
    }
}

@Composable
private fun OpenedReader(state: ReaderState, opened: Opened.Ready, settings: Settings) {
    when (val document = opened.document) {
        is TextDocument -> TextReader(state, document, opened.progress, settings)
        is PagedDocument -> PagedReader(state, document, opened.progress, settings)
    }
}

private fun Window.setBrightness(brightness: Float?) {
    attributes = attributes.apply {
        screenBrightness = brightness ?: BRIGHTNESS_OVERRIDE_NONE
    }
}

private fun Context.systemBrightness(): Float {
    val key = SystemSettings.SCREEN_BRIGHTNESS
    val level = SystemSettings.getInt(contentResolver, key, MAX_LEVEL / 2)
    return level / MAX_LEVEL.toFloat()
}

@Composable
private fun BrightnessSwipe(
    enabled: Boolean,
    swipe: Boolean,
    saved: Float?,
    onSave: (Float) -> Unit,
    content: @Composable () -> Unit,
) {
    val context = LocalContext.current
    val window = LocalActivity.current?.window
    val save by rememberUpdatedState(onSave)
    var brightness by remember(saved) { mutableStateOf(saved) }
    var dragging by remember { mutableStateOf(false) }
    var start by remember { mutableFloatStateOf(0f) }
    var travelled by remember { mutableFloatStateOf(0f) }
    SideEffect { window?.setBrightness(brightness.takeIf { enabled }) }
    DisposableEffect(window) { onDispose { window?.setBrightness(null) } }

    fun finish() {
        dragging = false
        brightness?.let(save)
    }
    val swiping = Modifier.pointerInput(Unit) {
        detectVerticalDragGestures(
            onDragStart = {
                start = brightness ?: context.systemBrightness()
                travelled = 0f
                brightness = start
                dragging = true
            },
            onDragEnd = ::finish,
            onDragCancel = ::finish,
        ) { change, dragged ->
            change.consume()
            travelled += dragged
            brightness = swipedBrightness(start, travelled, size.height)
        }
    }
    Box(if (enabled && swipe) swiping else Modifier) {
        content()
        if (dragging) brightness?.let { BrightnessBadge(it) }
    }
}

@Composable
private fun BoxScope.BrightnessBadge(brightness: Float) {
    val colors = Look.colors
    Row(
        Modifier.align(Alignment.Center)
            .background(colors.ink, CircleShape)
            .padding(horizontal = 18.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Rounded.BrightnessMedium, null, tint = colors.paper)
        val percent = "${(brightness * 100).roundToInt()} %"
        Text(percent, color = colors.paper, style = Look.type.label)
    }
}

@Composable
private fun rememberTextImport(state: ReaderState): () -> Unit {
    val picker = rememberLauncherForActivityResult(OpenDocument()) { uri ->
        val book = state.book
        if (uri != null && book != null) state.viewModel.importText(book, uri)
    }
    return { picker.launch(arrayOf("*/*")) }
}

@Composable
private fun OpenFailed(state: ReaderState) {
    val import = rememberTextImport(state)
    Column(Modifier.windowInsetsPadding(WindowInsets.systemBars)) {
        BackBar(state.navigator::back)
        val failed = stringResource(R.string.open_failed)
        val action = stringResource(R.string.import_book)
        EmptyAction(Icons.Rounded.ErrorOutline, failed, action, import)
    }
}

@Composable
private fun AudioReader(state: ReaderState) {
    val viewModel = state.viewModel
    val hasAudio by viewModel.hasAudio.collectAsStateWithLifecycle()
    if (!hasAudio) return OpenFailed(state)
    val askNotifications = rememberNotificationRequest()
    val import = rememberTextImport(state)
    val start = { viewModel.listen(state.title) { null } }
    LaunchedEffect(state.title) {
        if (state.title.isNotEmpty() && viewModel.shouldResumeAudio()) start()
    }
    ListenScreen(
        state.book,
        state.title,
        viewModel.work,
        onStart = { askNotifications(start) },
        onBack = state.navigator::back,
        onSettings = { state.navigator.settings(SettingsPage.Listening) },
        onImport = import,
    )
}

private fun AnnotatedString.Builder.appendBlock(block: Block, layout: PageLayout) {
    val fontSize = layout.style.fontSize.value
    val alignment = if (block.centered) TextAlign.Center else TextAlign.Unspecified
    val body = block.heading == 0 && !block.centered
    val indent = if (body) TextIndent(firstLine = PARAGRAPH_INDENT) else null
    val scale = HEADING_SCALE[block.heading]
    val paragraph = ParagraphStyle(
        textAlign = alignment,
        textIndent = indent,
        lineHeight = scale?.let { layout.style.lineHeight * it * HEADING_LEADING }
            ?: TextUnit.Unspecified,
        lineHeightStyle = scale?.let { HeadingLines },
    )
    withStyle(paragraph) {
        val start = length
        val heading = scale?.let {
            SpanStyle(fontSize = (fontSize * it).sp, fontWeight = FontWeight.Bold)
        }
        if (heading == null) {
            append(block.text)
        } else {
            withStyle(heading) { append(block.text) }
        }
        block.spans.forEach { span ->
            val style = SpanStyle(
                fontWeight = if (span.bold) FontWeight.Bold else null,
                fontStyle = if (span.italic) FontStyle.Italic else null,
            )
            addStyle(style, start + span.start, start + span.end)
        }
        block.notes.forEach { note ->
            val (from, to) = start + note.start to start + note.end
            addStyle(SpanStyle(color = layout.noteColor), from, to)
            addStringAnnotation(NOTE, note.text, from, to)
        }
    }
}

private class PageLayout(
    val measurer: TextMeasurer,
    val style: TextStyle,
    val noteColor: Color,
    val width: Int,
    val height: Int,
)

private fun textPages(
    section: Int,
    blocks: List<Block>,
    offset: Int,
    layout: PageLayout,
) = buildList {
    val text = buildAnnotatedString {
        blocks.forEach { appendBlock(it, layout) }
    }
    val measured = layout.measurer.measure(
        text, layout.style, constraints = Constraints(maxWidth = layout.width),
    )
    val paragraphs = text.paragraphStyles.map { it.start }.toSet()
    var line = 0
    while (line < measured.lineCount) {
        val top = measured.getLineTop(line)
        var last = line
        while (
            last + 1 < measured.lineCount &&
            measured.getLineBottom(last + 1) - top <= layout.height
        ) {
            last++
        }
        val start = measured.getLineStart(line)
        val end = measured.getLineEnd(last)
        if (text.substring(start, end).isNotBlank()) {
            val page = text.subSequence(start, end)
            add(TextPage(section, offset + start, page, continued = start !in paragraphs))
        }
        line = last + 1
    }
}

private fun sectionPages(
    document: TextDocument,
    section: Int,
    layout: PageLayout,
): List<TextPage> {
    val blocks = document.sections.getOrNull(section) ?: return emptyList()
    val starts = blockStarts(blocks)
    val pages = mutableListOf<TextPage>()
    var run = 0
    fun flush(end: Int) {
        if (end > run) {
            pages += textPages(section, blocks.subList(run, end), starts[run], layout)
        }
    }
    blocks.forEachIndexed { index, block ->
        if (block.image == null) return@forEachIndexed
        flush(index)
        pages += TextPage(section, starts[index], image = block.image)
        run = index + 1
    }
    flush(blocks.size)
    return pages
}

private suspend fun paginate(
    document: TextDocument,
    layout: PageLayout,
    known: Pair<Int, List<TextPage>>,
) = withContext(PAGINATION) {
    document.sections.indices
        .map { section ->
            if (section == known.first) return@map CompletableDeferred(known.second)
            async { sectionPages(document, section, layout) }
        }
        .awaitAll()
        .flatten()
}

private class Pagination(val pages: List<TextPage>, val complete: Boolean)

private fun List<TextPage>.indexAt(section: Int, offset: Int) =
    indexOfLast { it.section < section || (it.section == section && it.start <= offset) }
        .coerceAtLeast(0)

private fun TextPage.marked(
    highlights: List<Highlight>,
    query: String,
    selected: IntRange?,
    selectionColor: Color,
): AnnotatedString {
    val matches = matchRanges(text.text, query)
    val marks = highlights.mapNotNull { highlight ->
        highlight.rangeOn(section, start, text.length)?.let { highlight to it }
    }
    if (matches.isEmpty() && marks.isEmpty() && selected == null) return text
    return buildAnnotatedString {
        append(text)
        marks.forEach { (highlight, range) ->
            val underline = TextDecoration.Underline.takeIf {
                highlight.note.isNotBlank()
            }
            val style =
                SpanStyle(background = highlight.color.wash, textDecoration = underline)
            addStyle(style, range.first, range.last + 1)
        }
        matches.forEach {
            addStyle(SpanStyle(background = SEARCH_MATCH), it.first, it.last + 1)
        }
        selected?.let {
            addStyle(SpanStyle(background = selectionColor), it.first, it.last + 1)
        }
    }
}

private fun spokenRange(page: TextPage, narration: Narration, work: Int): IntRange? {
    if (!narration.active || narration.work != work) return null
    if (narration.section != page.section) return null
    val start = narration.offset - page.start
    val end = minOf(start + narration.text.length, page.text.length)
    return if (start in 0 until end) start until end else null
}

private fun DrawScope.spokenMark(
    layout: TextLayoutResult,
    range: IntRange,
    color: Color,
) {
    val reach = 4.dp.toPx()
    val corner = CornerRadius(6.dp.toPx())
    val first = layout.getLineForOffset(range.first)
    val last = layout.getLineForOffset(range.last)
    for (line in first..last) {
        val start = if (line == first) range.first else layout.getLineStart(line)
        val end = if (line == last) range.last else layout.getLineEnd(line, true) - 1
        if (end < start) continue
        val edges = listOf(layout.getBoundingBox(start), layout.getBoundingBox(end))
        val left = edges.minOf { it.left } - reach
        val right = edges.maxOf { it.right } + reach
        val top = layout.getLineTop(line)
        val size = Size(right - left, layout.getLineBottom(line) - top)
        drawRoundRect(color, Offset(left, top), size, corner)
    }
}

private fun TextPage.part(chosen: TextSelection?) = chosen
    ?.takeIf { it.section == section }
    ?.let { clippedRange(it.range.min, it.range.max, start, text.length) }

private fun TextPage.plain(): PageText {
    val paragraphs = text.paragraphStyles.map { it.start }
    return PageText(start, text.text, paragraphs.filter { it > 0 || !continued })
}

private class PageMarks(
    val placed: List<Pair<Bookmark, Int>>,
    val create: (Int) -> Bookmark,
) {
    fun on(page: Int) = placed.filter { it.second == page }.map { it.first }
}

private fun textMarks(bookmarks: List<Bookmark>, pages: List<TextPage>) = PageMarks(
    bookmarks.map { it to pages.indexAt(it.section, it.offset) },
) { index ->
    val page = pages[index]
    Bookmark(page.section, page.start, index, excerptOf(page.text))
}

@Composable
private fun TextReader(
    state: ReaderState,
    document: TextDocument,
    progress: Progress,
    settings: Settings,
) {
    val viewModel = state.viewModel
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val family = readerFontFamily(settings.readerFont)
    val style = readerStyle(settings, Look.colors.ink, family, state.language(settings))
    val margin = settings.margin.dp
    val bookmarks by viewModel.bookmarks.collectAsStateWithLifecycle()
    val highlights by viewModel.highlights.collectAsStateWithLifecycle()
    val hits by viewModel.hits.collectAsStateWithLifecycle()
    var position by rememberSaveable(stateSaver = jsonSaver()) {
        mutableStateOf(progress)
    }
    val docked = if (viewModel.listening()) READER_BAR else 0.dp
    val bottom = maxOf(margin, docked)

    BoxWithConstraints(
        Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.systemBars),
    ) {
        val side = sideMargin(maxWidth, margin)
        val top = maxOf(margin, READER_BAR)
        val (horizontal, vertical, topPixels) = with(LocalDensity.current) {
            Triple(side.roundToPx(), bottom.roundToPx(), top.roundToPx())
        }
        val width = constraints.maxWidth - 2 * horizontal
        val height = constraints.maxHeight - vertical - topPixels
        val scroll = state.scroll
        val framed = PaddingValues(side, top, side, bottom)
        val padding = if (scroll) PaddingValues(horizontal = side) else framed
        val pageHeight = with(LocalDensity.current) { height.toDp() }
        val noteColor = Look.colors.accent
        val pages by produceState<Pagination?>(
            null, document, width, height, style, noteColor,
        ) {
            val layout = PageLayout(measurer, style, noteColor, width, height)
            val section = position.section
            val opened = withContext(Dispatchers.Default) {
                sectionPages(document, section, layout)
            }
            if (value == null && opened.isNotEmpty()) value = Pagination(opened, false)
            value = Pagination(paginate(document, layout, section to opened), true)
        }
        val pagination = pages ?: return@BoxWithConstraints Loading()
        val current = pagination.pages
        if (current.isEmpty()) return@BoxWithConstraints OpenFailed(state)
        if (!pagination.complete) {
            if (position.listened) return@BoxWithConstraints Loading()
            val page = current[current.indexAt(position.section, position.offset)]
            OpeningPage(document, page, highlights, style, framed)
            return@BoxWithConstraints
        }
        val initial = remember(current) {
            if (position.listened) {
                position.pageIn(current.size)
            } else {
                current.indexAt(position.section, position.offset)
            }
        }
        val chapters = remember(document, current) {
            document.chapters.map { chapter ->
                chapter.title to current.indexOfFirst { it.section >= chapter.section }
            }
        }
        val marks = remember(bookmarks, current) { textMarks(bookmarks, current) }
        val origin = Offset(horizontal.toFloat(), if (scroll) 0f else topPixels.toFloat())
        val pager = rememberPagerState(initial) { current.size }
        LaunchedEffect(initial) {
            if (pager.currentPage != initial) pager.scrollToPage(initial)
        }
        val scope = rememberCoroutineScope()
        val haptic = LocalHapticFeedback.current
        val reduced = LocalReducedMotion.current
        val annotator = remember(current, origin) {
            Annotator(current, chapters, origin, scope) { target ->
                haptic.performHapticFeedback(HapticFeedbackType.TextHandleMove)
                if (reduced) return@Annotator pager.scrollToPage(target)
                pager.animateScrollToPage(target)
            }
        }
        val export = rememberNotesExport(state)
        Box(
            Modifier.matchParentSize().onGloballyPositioned {
                annotator.frame = it.area()
            },
        )
        LaunchedEffect(pager.currentPage) { annotator.keepOn(pager.currentPage) }
        val narration by viewModel.narrator.state.collectAsStateWithLifecycle()
        val narrated = narration.active && narration.work == viewModel.work
        val spokenPage = if (narrated && narration.playing) {
            current.indexAt(narration.section, narration.offset)
        } else {
            null
        }
        LaunchedEffect(spokenPage) {
            spokenPage?.let {
                if (it != pager.currentPage) pager.animateScrollToPage(it)
            }
        }
        BackHandler(annotator.selection != null) { annotator.clear() }
        val zoom = remember { mutableStateOf(Zoom()) }
        LaunchedEffect(zoom.value.zoomed) { if (zoom.value.zoomed) annotator.clear() }
        fun pageProgress(index: Int): Progress {
            val page = current[index]
            val start =
                Progress(progress.file, page.section, page.start, index, current.size)
            val next = current.getOrNull(index + 1)
                ?.let { Progress(progress.file, it.section, it.start) }
            return keptPosition(viewModel.stored.value, start, next)
        }
        Pages(
            pager,
            state,
            chapters,
            marks,
            onSearch = { viewModel.showSearch = true },
            search = { onSelect ->
                SearchPanel(
                    viewModel,
                    hits,
                    chapters,
                    pageOf = { current.indexAt(it.section, it.offset) },
                    onSelect = onSelect,
                )
            },
            rightToLeft = pagesRightToLeft(
                settings.rightToLeft,
                document.rightToLeft,
            ),
            spoken = spokenPage,
            scrollPage = ScrollPage(
                pageHeight,
                PaddingValues(top = top, bottom = bottom),
            ),
            save = { index -> pageProgress(index).also { position = it } },
            notes = { onSelect -> NotesTab(state, current, export, onSelect) },
            onTap = { index, offset ->
                val at = zoom.value.content(offset)
                annotator.tap(
                    index,
                    at,
                    highlights,
                    onNote = { viewModel.footnote = it },
                ) { viewModel.editing = Editing(it.created) }
            },
            onListen = {
                position = pageProgress(pager.currentPage)
                viewModel.listen(state.title) { sourceOf(document, position) }
            },
            highlightsSpoken = true,
            zoom = zoom,
            doubleTapZoom = false,
        ) { index ->
            val page = current[index]
            val shown = if (index == pager.currentPage) zoom.value else Zoom()
            val clip = if (shown.zoomed) Modifier.clipToBounds() else Modifier
            Box(Modifier.fillMaxSize().then(clip).zoomed(shown)) {
                if (page.image == null) {
                    AnnotatedPage(
                        state, index, page, annotator, style, padding, !shown.zoomed,
                    )
                } else {
                    PageImage(document, page.image)
                }
            }
        }
        SelectionActions(state, annotator)
        HighlightEditor(state)
        DefinitionSheet(state)
        FootnoteSheet(viewModel)
        val above = Modifier.align(Alignment.BottomCenter).padding(bottom = docked)
        UndoRemove(viewModel, above)
    }
}

@Composable
private fun OpeningPage(
    document: TextDocument,
    page: TextPage,
    highlights: List<Highlight>,
    style: TextStyle,
    padding: PaddingValues,
) {
    if (page.image != null) return PageImage(document, page.image)
    val text = remember(page, highlights) {
        page.marked(highlights, "", null, Color.Unspecified)
    }
    Text(text, Modifier.fillMaxWidth().padding(padding), style = style)
}

@Composable
private fun UndoRemove(viewModel: ReaderViewModel, modifier: Modifier) {
    if (viewModel.removed == null) return
    Notice(
        stringResource(R.string.highlight_removed),
        stringResource(R.string.undo),
        modifier.navigationBarsPadding(),
        onAction = viewModel::restoreHighlight,
    ) { viewModel.removed = null }
}

private fun LayoutCoordinates.area() = Rect(positionInRoot(), size.toSize())

@Stable
private class Annotator(
    val pages: List<TextPage>,
    val chapters: List<Pair<String, Int>>,
    val origin: Offset,
    val scope: CoroutineScope,
    val turnTo: suspend (Int) -> Unit,
) {
    var selection by mutableStateOf<TextSelection?>(null)
    var frame by mutableStateOf(Rect.Zero)
    val layouts = mutableMapOf<Int, TextLayoutResult>()
    private val areas = mutableStateMapOf<Int, Rect>()
    private var anchor = TextRange.Zero
    private var source: Int? = null
    private var turn: Job? = null

    fun place(index: Int, area: Rect) {
        if (areas[index] != area) areas[index] = area
    }

    fun forget(index: Int) {
        areas -= index
        layouts -= index
        if (source == index) settle()
    }

    fun clear() {
        stopTurn()
        selection = null
    }

    fun keepOn(index: Int) {
        if (pages[index].part(selection) == null) clear()
    }

    fun settle() {
        stopTurn()
        source = null
        selection = selection?.copy(settled = true)?.takeUnless { it.range.collapsed }
    }

    fun begin(index: Int, word: TextRange) {
        val page = pages[index]
        source = index
        anchor = TextRange(page.start + word.min, page.start + word.max)
        selection = TextSelection(page.section, anchor)
    }

    fun stretch(index: Int, position: Offset) {
        val point = position + (areaOf(index) ?: return).topLeft
        drag(point, reach = 0f) {
            TextRange(minOf(anchor.min, it.min), maxOf(anchor.max, it.max))
        }
    }

    fun moveEdge(start: Boolean, point: Offset, reach: Float) =
        drag(point, reach) { word -> movedEdge(selection?.range ?: word, start, word) }

    fun tap(
        index: Int,
        offset: Offset,
        highlights: List<Highlight>,
        onNote: (String) -> Unit,
        onEdit: (Highlight) -> Unit,
    ): Boolean {
        if (selection != null) {
            clear()
            return true
        }
        val char = layouts[index]?.charAt(offset - origin) ?: return false
        val page = pages[index]
        val note = page.text.getStringAnnotations(NOTE, maxOf(0, char - 1), char + 1)
        note.firstOrNull()?.let {
            onNote(it.item)
            return true
        }
        val hit = highlights.at(page.section, page.start + char) ?: return false
        onEdit(hit)
        return true
    }

    fun cursor(chosen: TextSelection, start: Boolean): Rect? {
        val edge = if (start) chosen.range.min else chosen.range.max - 1
        val index = shown().firstOrNull { index ->
            val page = pages[index]
            page.section == chosen.section && edge - page.start in page.text.indices
        } ?: return null
        val offset = edge - pages[index].start + if (start) 0 else 1
        return layouts[index]?.getCursorRect(offset)?.translate(areaOf(index)!!.topLeft)
    }

    fun bounds(chosen: TextSelection) = shown()
        .mapNotNull { index ->
            val part = pages[index].part(chosen) ?: return@mapNotNull null
            layouts[index]?.getPathForRange(part.first, part.last + 1)
                ?.getBounds()
                ?.translate(areaOf(index)!!.topLeft)
        }
        .reduceOrNull { all, next ->
            Rect(
                minOf(all.left, next.left),
                minOf(all.top, next.top),
                maxOf(all.right, next.right),
                maxOf(all.bottom, next.bottom),
            )
        }

    fun textOf(chosen: TextSelection): String {
        val section = pages.filter { it.section == chosen.section }.map { it.plain() }
        return selectedText(section, chosen.range.min, chosen.range.max)
    }

    fun highlightOf(
        chosen: TextSelection,
        color: HighlightColor = HighlightColor.Yellow,
    ): Highlight {
        val page = pages.indexAt(chosen.section, chosen.range.min)
        return Highlight(
            chosen.section,
            chosen.range.min,
            chosen.range.max,
            textOf(chosen),
            color = color,
            chapter = chapterAt(chapters, page)?.first.orEmpty(),
            created = System.currentTimeMillis(),
        )
    }

    private fun areaOf(index: Int) = areas[index]?.translate(-frame.topLeft)

    private fun shown(): List<Int> {
        val screen = Rect(Offset.Zero, frame.size)
        return areas.keys.sorted().filter { areaOf(it)?.overlaps(screen) == true }
    }

    private fun stopTurn() {
        turn?.cancel()
        turn = null
    }

    private fun drag(point: Offset, reach: Float, grown: (TextRange) -> TextRange) {
        val shown = shown().associateWith { areaOf(it)!! }
        if (shown.isEmpty()) return
        val under = shown.entries.firstOrNull { point.y in it.value.top..it.value.bottom }
        val top = maxOf(0f, shown.values.minOf { it.top })
        val bottom = minOf(frame.height - reach, shown.values.maxOf { it.bottom })
        val step = if (under == null) turnStep(point.y, top, bottom) else 0
        if (step == 0) stopTurn()
        if (turn != null) return
        if (under != null) return select(under.key, grown) { wordAt(under.key, point) }
        if (step == 0) return
        val edge = if (step > 0) shown.keys.last() else shown.keys.first()
        select(edge, grown) { edgeWord(it, first = step < 0) }
        turn = scope.launch {
            delay(TURN_DELAY)
            turnPage(edge + step, first = step > 0, grown)
        }
    }

    private suspend fun turnPage(
        target: Int,
        first: Boolean,
        grown: (TextRange) -> TextRange,
    ) {
        val page = pages.getOrNull(target) ?: return
        select(target, grown) { edgeWord(it, first) }
        if (page.part(selection) != null) turnTo(target)
    }

    private fun wordAt(index: Int, point: Offset): TextRange? {
        val layout = layouts[index] ?: return null
        val position = point - (areaOf(index) ?: return null).topLeft
        return layout.getWordBoundary(layout.getOffsetForPosition(position))
    }

    private fun select(
        index: Int,
        grown: (TextRange) -> TextRange,
        wordIn: (String) -> TextRange?,
    ) {
        val page = pages[index]
        val chosen = selection?.takeIf { it.section == page.section } ?: return
        val word = wordIn(page.text.text) ?: return
        val placed = TextRange(page.start + word.min, page.start + word.max)
        selection = chosen.copy(range = grown(placed), settled = false)
    }
}

@Composable
private fun AnnotatedPage(
    state: ReaderState,
    index: Int,
    page: TextPage,
    annotator: Annotator,
    style: TextStyle,
    padding: PaddingValues,
    selectable: Boolean,
) {
    val viewModel = state.viewModel
    val highlights by viewModel.highlights.collectAsStateWithLifecycle()
    val hits by viewModel.hits.collectAsStateWithLifecycle()
    val haptic = LocalHapticFeedback.current
    val selectionColor = LocalTextSelectionColors.current.backgroundColor
    val selected = page.part(annotator.selection)
    val narration by viewModel.narrator.state.collectAsStateWithLifecycle()
    val spoken = spokenRange(page, narration, viewModel.work)
    val coverAccent = Look.colors.tinted(coverTone(state.book)).accent
    val spokenColor = coverAccent.copy(alpha = SPOKEN_ALPHA)
    val text = remember(page, highlights, hits.query, selected, selectionColor) {
        page.marked(highlights, hits.query, selected, selectionColor)
    }
    var layout by remember { mutableStateOf<TextLayoutResult?>(null) }
    DisposableEffect(annotator, index) { onDispose { annotator.forget(index) } }
    val selection = Modifier.wordSelection(
        { annotator.layouts[index] },
        onStart = {
            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
            viewModel.chrome = false
            annotator.begin(index, it)
        },
        onDrag = { annotator.stretch(index, it) },
        onEnd = annotator::settle,
    )
    Text(
        text,
        style = style,
        onTextLayout = {
            annotator.layouts[index] = it
            layout = it
        },
        modifier = Modifier.fillMaxWidth()
            .padding(padding)
            .drawBehind {
                val shown = layout ?: return@drawBehind
                spoken?.let { spokenMark(shown, it, spokenColor) }
            }
            .onGloballyPositioned { annotator.place(index, it.area()) }
            .then(if (selectable) selection else Modifier),
    )
}

@Composable
private fun SelectionActions(state: ReaderState, annotator: Annotator) {
    val chosen = annotator.selection ?: return
    val reach = with(LocalDensity.current) { HANDLE_TOUCH.toPx() }
    listOf(true, false).forEach { start ->
        SelectionHandle(
            annotator.cursor(chosen, start),
            { annotator.moveEdge(start, it, reach) },
            annotator::settle,
        )
    }
    if (!chosen.settled) return
    val anchor = annotator.bounds(chosen) ?: return
    val viewModel = state.viewModel
    val context = LocalContext.current
    val word = annotator.textOf(chosen).trim()
    fun add(color: HighlightColor, writing: Boolean) {
        val highlight = annotator.highlightOf(chosen, color)
        viewModel.addHighlight(highlight)
        if (writing) viewModel.editing = Editing(highlight.created, writing = true)
        annotator.clear()
    }
    SelectionBar(
        anchor,
        onHighlight = { add(it, writing = false) },
        onNote = { add(HighlightColor.Yellow, writing = true) },
        onCopy = {
            viewModel.copy(annotator.textOf(chosen))
            annotator.clear()
        },
        onShare = {
            val quote =
                quoteText(annotator.highlightOf(chosen), state.title, state.author)
            context.shareText(quote, state.title)
            annotator.clear()
        },
        onDefine = {
            viewModel.defining = word
            annotator.clear()
        }.takeIf { word.none(Char::isWhitespace) },
    )
}

@Composable
private fun DefinitionSheet(state: ReaderState) {
    val viewModel = state.viewModel
    val word = viewModel.defining ?: return
    val context = LocalContext.current
    val uri = LocalUriHandler.current
    val settings = loadedSettings() ?: Settings()
    val language = state.language(settings)
    val speech = rememberWordSpeech(language)
    val definition by produceState<String?>("", word, language) {
        value = viewModel.define(word, language)
    }
    Sheet(onDismiss = { viewModel.defining = null }, title = word) {
        val text = definition ?: stringResource(R.string.no_definition)
        val html = '<' in text
        val styled = if (html) AnnotatedString.fromHtml(text) else AnnotatedString(text)
        Text(styled, style = Look.type.body)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            val listen = stringResource(R.string.listen)
            Pill(listen, icon = Icons.AutoMirrored.Rounded.VolumeUp) {
                speech.speak(word)
            }
            if (settings.isOffline(context)) return@Row
            Pill(stringResource(R.string.wikipedia), kind = PillKind.Bare) {
                uri.openUri("https://$language.wikipedia.org/wiki/${Uri.encode(word)}")
            }
        }
    }
}

@Composable
private fun rememberWordSpeech(language: String): WordSpeech {
    val context = LocalContext.current
    val speech =
        remember(language) { WordSpeech(context, Locale.forLanguageTag(language)) }
    DisposableEffect(speech) { onDispose(speech::close) }
    return speech
}

private class WordSpeech(context: Context, private val locale: Locale) {
    private val engine = TextToSpeech(context.applicationContext) { status ->
        if (status == TextToSpeech.SUCCESS) ready = true
    }
    private var ready = false

    fun speak(word: String) {
        if (!ready) return
        engine.language = locale
        engine.speak(word, TextToSpeech.QUEUE_FLUSH, null, word)
    }

    fun close() = engine.shutdown()
}

@Composable
private fun FootnoteSheet(viewModel: ReaderViewModel) {
    val note = viewModel.footnote ?: return
    Sheet(onDismiss = { viewModel.footnote = null }) {
        Text(note, style = Look.type.body)
    }
}

@Composable
private fun rememberNotesExport(state: ReaderState): (NotesAction) -> Unit {
    val viewModel = state.viewModel
    val context = LocalContext.current
    val highlights by viewModel.highlights.collectAsStateWithLifecycle()
    fun launcher(format: NotesFormat) = CreateDocument(format.mimeType)
    val markdown = rememberLauncherForActivityResult(launcher(NotesFormat.Markdown)) {
        it?.let { uri -> viewModel.exportNotes(uri, NotesFormat.Markdown) }
    }
    val readwise = rememberLauncherForActivityResult(launcher(NotesFormat.Readwise)) {
        it?.let { uri -> viewModel.exportNotes(uri, NotesFormat.Readwise) }
    }
    return { action ->
        when (action) {
            NotesAction.Share -> {
                val notes = BookNotes(state.title, state.author, highlights)
                context.shareText(notesMarkdown(listOf(notes)), state.title)
            }

            NotesAction.Markdown ->
                markdown.launch(notesFileName(state.title, NotesFormat.Markdown))

            NotesAction.Readwise ->
                readwise.launch(notesFileName(state.title, NotesFormat.Readwise))
        }
    }
}

@Composable
private fun NotesTab(
    state: ReaderState,
    pages: List<TextPage>,
    onExport: (NotesAction) -> Unit,
    onSelect: (Int) -> Unit,
) {
    val viewModel = state.viewModel
    val highlights by viewModel.highlights.collectAsStateWithLifecycle()
    val placed = remember(highlights, pages) {
        highlights.inReadingOrder().map { it to pages.indexAt(it.section, it.start) }
    }
    NotesList(
        placed,
        onSelect,
        onEdit = {
            viewModel.showChapters = false
            viewModel.editing = Editing(it.created)
        },
        onExport = onExport,
    )
}

@Composable
private fun HighlightEditor(state: ReaderState) {
    val viewModel = state.viewModel
    val context = LocalContext.current
    val highlights by viewModel.highlights.collectAsStateWithLifecycle()
    val editing = viewModel.editing ?: return
    val highlight = highlights.firstOrNull { it.created == editing.created } ?: return
    HighlightSheet(
        highlight,
        editing.writing,
        onSave = viewModel::updateHighlight,
        onDelete = { viewModel.removeHighlight(highlight) },
        onShare = {
            context.shareText(quoteText(it, state.title, state.author), state.title)
        },
        onDismiss = { viewModel.editing = null },
    )
}

@Composable
private fun PageImage(document: TextDocument, path: String) {
    val image by produceState<ByteArray?>(null, path) {
        value = withContext(Dispatchers.IO) { document.image(path) }
    }
    AsyncImage(
        image,
        contentDescription = null,
        contentScale = ContentScale.Fit,
        modifier = Modifier.fillMaxSize().padding(PAGE_PADDING),
    )
}

@Composable
private fun PagedReader(
    state: ReaderState,
    document: PagedDocument,
    progress: Progress,
    settings: Settings,
) {
    val count = document.pageCount
    val pager =
        rememberPagerState(progress.page.coerceIn(0, maxOf(0, count - 1))) { count }
    val bookmarks by state.viewModel.bookmarks.collectAsStateWithLifecycle()
    val marks = remember(bookmarks, count) {
        PageMarks(bookmarks.map { it to it.page.coerceIn(0, maxOf(0, count - 1)) }) {
            Bookmark(page = it)
        }
    }
    val narration by state.viewModel.narrator.state.collectAsStateWithLifecycle()
    val spoken = narration.section.takeIf {
        narration.playing && narration.work == state.viewModel.work
    }
    val hasAudio by state.viewModel.hasAudio.collectAsStateWithLifecycle()
    val listening = state.viewModel.listening()
    LaunchedEffect(spoken) {
        spoken?.let { if (it != pager.currentPage) pager.animateScrollToPage(it) }
    }
    val zoom = remember { mutableStateOf(Zoom()) }
    var rightToLeft by rememberSaveable {
        mutableStateOf(
            progress.rightToLeft
                ?: pagesRightToLeft(settings.rightToLeft, document.rightToLeft),
        )
    }
    fun progressAt(page: Int) =
        progress.copy(page = page, pages = count, rightToLeft = rightToLeft)

    BoxWithConstraints(
        Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.systemBars),
    ) {
        val width = constraints.maxWidth
        val height = constraints.maxHeight
        val docked = if (listening) READER_BAR else 0.dp
        val dockPixels = with(LocalDensity.current) { docked.roundToPx() }
        val pageSize = IntSize(width, height - dockPixels)
        Pages(
            pager,
            state.copy(onFontScale = null),
            emptyList(),
            marks,
            onSearch = null,
            save = ::progressAt,
            onListen = {
                state.viewModel.listen(state.title) {
                    val pdf = document as? PdfDocument
                    pdf?.let { sourceOf(it, progressAt(pager.currentPage)) }
                }
            }.takeIf { document is PdfDocument || hasAudio },
            zoom = zoom,
            rightToLeft = rightToLeft,
            onDirection = {
                rightToLeft = !rightToLeft
                state.viewModel.save(progressAt(pager.currentPage), pagesRead = 0)
            },
        ) {
            val shown = if (it == pager.currentPage) zoom.value else Zoom()
            Box(Modifier.padding(bottom = docked)) {
                DocumentPage(document, it, pageSize, shown)
            }
        }
    }
}

@Composable
private fun DocumentPage(document: PagedDocument, index: Int, size: IntSize, zoom: Zoom) {
    val page by produceState<Result<Any>?>(null, index, size) {
        value = withContext(Dispatchers.IO) {
            runSuspendCatching { document.page(index, size.width, size.height) }
        }
    }
    var failed by remember(page) { mutableStateOf(false) }
    val context = LocalPlatformContext.current
    Box(Modifier.fillMaxSize().clipToBounds(), contentAlignment = Alignment.Center) {
        val image = page?.getOrNull()
        if (page == null) return@Box Ring(null, size = 32.dp)
        if (image == null || failed) {
            val message = stringResource(R.string.page_failed)
            return@Box EmptyState(Icons.Rounded.BrokenImage, message)
        }
        val request = remember(image, size) {
            ImageRequest.Builder(context)
                .data(image)
                .size(size.width * DETAIL, size.height * DETAIL)
                .build()
        }
        val description = stringResource(R.string.page_of, index + 1, document.pageCount)
        AsyncImage(
            request,
            contentDescription = description,
            contentScale = ContentScale.Fit,
            onError = { failed = true },
            modifier = Modifier.fillMaxSize().zoomed(zoom),
        )
        if (document is PdfDocument && zoom.zoomed) {
            SharpPdfPage(document, index, size, zoom)
        }
    }
}

@Composable
private fun SharpPdfPage(pdf: PdfDocument, index: Int, size: IntSize, zoom: Zoom) {
    val sharp by produceState<Pair<Zoom, ImageBitmap>?>(null, zoom) {
        delay(SHARPEN_DELAY)
        val rendered = withContext(Dispatchers.IO) {
            runSuspendCatching {
                val (left, top) = zoom.offset
                pdf.zoomedPage(index, size.width, size.height, zoom.scale, left, top)
            }.getOrNull()
        }
        value = rendered?.let { zoom to it.asImageBitmap() }
    }
    sharp?.takeIf { it.first == zoom }?.let {
        Image(it.second, contentDescription = null, Modifier.fillMaxSize())
    }
}

private fun chromeEnter(reduced: Boolean, offset: (Int) -> Int) =
    if (reduced) EnterTransition.None else fadeIn() + slideInVertically { offset(it) }

private fun chromeExit(reduced: Boolean, offset: (Int) -> Int) =
    if (reduced) ExitTransition.None else fadeOut() + slideOutVertically { offset(it) }

internal fun pagesRightToLeft(setting: Boolean, book: Boolean) = setting || book

internal enum class TapAction { Previous, Next, Menu }

private const val TURN_ZONE = 0.25f

internal fun tapAction(
    x: Float,
    width: Int,
    menuShown: Boolean,
    rightToLeft: Boolean = false,
) = when {
    menuShown -> TapAction.Menu
    x < width * TURN_ZONE -> if (rightToLeft) TapAction.Next else TapAction.Previous
    x > width * (1 - TURN_ZONE) -> if (rightToLeft) TapAction.Previous else TapAction.Next
    else -> TapAction.Menu
}

private const val MAX_ZOOM = 5f
private const val DOUBLE_TAP_ZOOM = 2.5f
private const val DETAIL = 2
private const val SHARPEN_DELAY = 150L

@Immutable
internal data class Zoom(val scale: Float = 1f, val offset: Offset = Offset.Zero) {
    val zoomed
        get() = scale > 1f

    fun by(centroid: Offset, factor: Float, pan: Offset, size: Size): Zoom {
        val scaled = (scale * factor).coerceIn(1f, MAX_ZOOM)
        val moved = centroid - (centroid - offset) * (scaled / scale) + pan
        val x = moved.x.coerceIn(size.width * (1 - scaled), 0f)
        val y = moved.y.coerceIn(size.height * (1 - scaled), 0f)
        return Zoom(scaled, Offset(x, y))
    }

    fun toggled(at: Offset, size: Size) =
        if (zoomed) Zoom() else by(at, DOUBLE_TAP_ZOOM, Offset.Zero, size)

    fun content(point: Offset) = (point - offset) / scale
}

private fun Modifier.zoomed(zoom: Zoom) = graphicsLayer {
    transformOrigin = TransformOrigin(0f, 0f)
    scaleX = zoom.scale
    scaleY = zoom.scale
    translationX = zoom.offset.x
    translationY = zoom.offset.y
}

private fun chapterAt(chapters: List<Pair<String, Int>>, page: Int) =
    chapters.lastOrNull { it.second in 0..page }

@Composable
private fun Pages(
    pager: PagerState,
    state: ReaderState,
    chapters: List<Pair<String, Int>>,
    marks: PageMarks,
    onSearch: (() -> Unit)?,
    save: (Int) -> Progress,
    notes: (@Composable (onSelect: (Int) -> Unit) -> Unit)? = null,
    search: (@Composable (onSelect: (Int) -> Unit) -> Unit)? = null,
    onTap: (Int, Offset) -> Boolean = { _, _ -> false },
    onListen: (() -> Unit)? = null,
    highlightsSpoken: Boolean = false,
    zoom: MutableState<Zoom>? = null,
    doubleTapZoom: Boolean = true,
    rightToLeft: Boolean = false,
    onDirection: (() -> Unit)? = null,
    spoken: Int? = null,
    scrollPage: ScrollPage? = null,
    page: @Composable (Int) -> Unit,
) {
    val viewModel = state.viewModel
    val spokenPage by rememberUpdatedState(spoken)
    val askNotifications = rememberNotificationRequest()
    val tapped by rememberUpdatedState(onTap)
    val heard = heardOf(viewModel.work)
    val listening = heard != null || viewModel.starting
    val scope = rememberCoroutineScope()
    var chrome by viewModel::chrome
    var showChapters by viewModel::showChapters
    var showText by rememberSaveable { mutableStateOf(false) }
    var furthest by rememberSaveable { mutableIntStateOf(pager.currentPage) }
    var previous by rememberSaveable { mutableIntStateOf(pager.currentPage) }
    val chapter = chapterAt(chapters, pager.currentPage)
    val focus = remember { FocusRequester() }
    val reduced = LocalReducedMotion.current
    fun turn(page: Int) = scope.launch {
        if (reduced) pager.scrollToPage(page) else pager.animateScrollToPage(page)
    }

    var jump by remember(pager.pageCount) { mutableStateOf<Jump?>(null) }
    fun jumpTo(page: Int) {
        jump = jump.then(pager.currentPage, page)
        showChapters = false
        viewModel.showSearch = false
        chrome = false
        scope.launch { pager.scrollToPage(page) }
    }

    fun tap(index: Int, offset: Offset, width: Int) {
        if (listening && viewModel.listenOpen) {
            viewModel.listenOpen = false
            return
        }
        if (tapped(index, offset)) return
        if (state.scroll) {
            chrome = !chrome
            return
        }
        when (tapAction(offset.x, width, chrome, rightToLeft)) {
            TapAction.Previous -> turn(index - 1)
            TapAction.Next -> turn(index + 1)
            TapAction.Menu -> chrome = !chrome
        }
    }

    LaunchedEffect(chrome, showChapters, viewModel.showSearch) {
        if (!chrome && !showChapters && !viewModel.showSearch) focus.requestFocus()
    }

    LaunchedEffect(onListen != null) {
        if (onListen != null && viewModel.shouldResumeAudio()) onListen()
    }

    BackHandler(listening && viewModel.listenOpen) { viewModel.listenOpen = false }

    LaunchedEffect(chrome) { if (chrome) viewModel.listenOpen = false }

    LaunchedEffect(pager.currentPage) { zoom?.value = Zoom() }

    var pageSize by remember { mutableStateOf(Size.Zero) }
    val transform = rememberTransformableState { centroid, factor, pan, _ ->
        zoom?.let { it.value = it.value.by(centroid, factor, pan, pageSize) }
    }
    val zoomGestures = zoom?.let {
        Modifier.transformable(transform, canPan = { _ -> it.value.zoomed })
    } ?: Modifier
    val direction = LocalLayoutDirection.current
    val pageDirection = if (rightToLeft) LayoutDirection.Rtl else direction

    LaunchedEffect(pager.settledPage) {
        val settled = pager.settledPage
        handPagesRead(previous, settled, furthest, spokenPage)?.let { read ->
            viewModel.save(save(settled), read)
        }
        viewModel.settle(forward = settled - previous == 1)
        if (settled == jump?.from) jump = null
        furthest = maxOf(furthest, settled)
        previous = settled
    }

    val pageLabel =
        stringResource(R.string.page_of, pager.settledPage + 1, pager.pageCount)
    val controls = stringResource(R.string.toggle_controls)
    val nextPage = stringResource(R.string.next_page)
    val previousPage = stringResource(R.string.previous_page)
    fun pageActions(index: Int) = listOf(
        CustomAccessibilityAction(nextPage) {
            turn(index + 1)
            true
        },
        CustomAccessibilityAction(previousPage) {
            turn(index - 1)
            true
        },
    )

    Box(
        Modifier.fillMaxSize()
            .semantics {
                contentDescription = pageLabel
                liveRegion = LiveRegionMode.Polite
            }
            .focusRequester(focus)
            .focusable()
            .onPreviewKeyEvent { event ->
                val step = pageStep(event.key, state.volumeKeys, rightToLeft)
                if (step != null && event.type == KeyEventType.KeyDown) {
                    turn(pager.currentPage + step)
                }
                step != null
            },
    ) {
        CompositionLocalProvider(LocalLayoutDirection provides pageDirection) {
            ReaderPager(
                pager,
                state.scroll,
                scrollPage,
                userScrollEnabled = zoom?.value?.zoomed != true,
            ) { index ->
                Box(
                    Modifier.fillMaxSize()
                        .onSizeChanged { pageSize = it.toSize() }
                        .semantics {
                            onClick(controls) {
                                chrome = !chrome
                                true
                            }
                            customActions = pageActions(index)
                        }
                        .then(zoomGestures)
                        .pointerInput(rightToLeft, zoom) {
                            val toggleZoom = zoom?.takeIf { doubleTapZoom }?.let {
                                { at: Offset ->
                                    it.value = it.value.toggled(at, size.toSize())
                                }
                            }
                            detectTapGestures(
                                onDoubleTap = toggleZoom,
                                onLongPress = {},
                            ) { tap(index, it, size.width) }
                        },
                ) {
                    page(index)
                    if (marks.on(index).isNotEmpty()) BookmarkRibbon()
                }
            }
        }
        CoverTheme(learnedCoverTone(state.book)) {
            AnimatedVisibility(
                chrome,
                enter = chromeEnter(reduced) { -it / 2 },
                exit = chromeExit(reduced) { -it / 2 },
                modifier = Modifier.align(Alignment.TopCenter),
            ) {
                val onPage = marks.on(pager.currentPage)
                val contents =
                    if (chapters.isEmpty()) SheetTab.Saved else SheetTab.Contents
                ReaderTopBar(
                    state,
                    bookmarked = onPage.isNotEmpty(),
                    onBookmark = {
                        viewModel.toggleBookmark(onPage) {
                            marks.create(pager.currentPage)
                        }
                    },
                    onSearch = onSearch,
                    contents = contents,
                    onContents = { showChapters = true },
                    listening = listening,
                    onListen = onListen?.let { start ->
                        {
                            if (listening) {
                                chrome = false
                                viewModel.listenOpen = true
                            } else {
                                askNotifications(start)
                            }
                        }
                    },
                    rightToLeft = rightToLeft,
                    onDirection = onDirection,
                )
            }
            Column(Modifier.align(Alignment.BottomCenter).imePadding()) {
                AnimatedVisibility(
                    chrome,
                    enter = chromeEnter(reduced) { it },
                    exit = chromeExit(reduced) { it },
                ) {
                    val page = pager.currentPage
                    ReaderBottomBar(
                        pager,
                        chapter?.first,
                        timeLeft(viewModel.pace, chapters, page, pager.pageCount),
                        state.onFontScale?.let { { showText = true } },
                        pageDirection,
                        jump?.from?.takeIf { it != page },
                        onReturn = {
                            jump?.let { scope.launch { pager.scrollToPage(it.from) } }
                            jump = null
                        },
                    ) { target ->
                        jump = jump.then(page, target)
                        scope.launch { pager.scrollToPage(target) }
                    }
                }
                AnimatedVisibility(
                    listening,
                    enter = chromeEnter(reduced) { it },
                    exit = chromeExit(reduced) { it },
                ) {
                    ListenDock(
                        viewModel.work,
                        state.title,
                        heard,
                        viewModel.listenOpen,
                        showSpoken = !highlightsSpoken,
                        onExpand = { open ->
                            viewModel.listenOpen = open
                            if (open) chrome = false
                        },
                        // Dock drags scroll the sheet and never swipe brightness.
                        onSettings = { state.navigator.settings(SettingsPage.Listening) },
                        modifier = Modifier
                            .pointerInput(Unit) {
                                detectVerticalDragGestures { change, _ ->
                                    change.consume()
                                }
                            }
                            .dockFrame(),
                    )
                }
            }
            state.onFontScale?.let { scale ->
                if (showText) TextSheet(scale) { showText = false }
            }
            if (showChapters) {
                ContentsSheet(
                    chapters,
                    chapter,
                    marks.placed,
                    pager.pageCount,
                    notes,
                    onDismiss = { showChapters = false },
                    onRemove = viewModel::removeBookmark,
                    onSelect = ::jumpTo,
                )
            }
        }
        if (viewModel.showSearch) search?.invoke(::jumpTo)
    }
}

private data class ScrollPage(val height: Dp, val padding: PaddingValues)

@Composable
private fun ReaderPager(
    pager: PagerState,
    scroll: Boolean,
    scrollPage: ScrollPage?,
    userScrollEnabled: Boolean,
    page: @Composable PagerScope.(Int) -> Unit,
) {
    if (!scroll) {
        return HorizontalPager(
            pager,
            Modifier.fillMaxSize(),
            beyondViewportPageCount = 1,
            userScrollEnabled = userScrollEnabled,
            pageContent = page,
        )
    }
    VerticalPager(
        pager,
        Modifier.fillMaxSize(),
        contentPadding = scrollPage?.padding ?: PaddingValues(),
        pageSize = scrollPage?.let { PageSize.Fixed(it.height) } ?: PageSize.Fill,
        beyondViewportPageCount = 1,
        userScrollEnabled = userScrollEnabled,
        flingBehavior = freeFling(),
        pageContent = page,
    )
}

@Composable
private fun freeFling(): TargetedFlingBehavior {
    val decay = ScrollableDefaults.flingBehavior()
    return remember(decay) {
        object : TargetedFlingBehavior {
            override suspend fun ScrollScope.performFling(
                initialVelocity: Float,
                onRemainingDistanceUpdated: (Float) -> Unit,
            ) = with(decay) { performFling(initialVelocity) }
        }
    }
}

@Composable
private fun Modifier.floating(shape: Shape): Modifier {
    val lift = if (Look.colors.plain) 0.dp else 14.dp
    return shadow(lift, shape).surface(shape).blockTouches()
}

@Composable
private fun Modifier.dockFrame() =
    fillMaxWidth().padding(horizontal = 10.dp, vertical = 8.dp).floating(Corners.card)

@Composable
private fun ReaderViewModel.listening() = heardOf(work) != null || starting

@Composable
private fun rememberNotificationRequest(): (() -> Unit) -> Unit {
    val context = LocalContext.current
    val request = rememberLauncherForActivityResult(RequestPermission()) {}
    var pending by remember { mutableStateOf<(() -> Unit)?>(null) }
    pending?.let { then ->
        ConfirmSheet(
            stringResource(R.string.notifications_title),
            stringResource(R.string.notifications_rationale),
            stringResource(R.string.allow),
            onDismiss = {
                pending = null
                then()
            },
            danger = false,
        ) { request.launch(POST_NOTIFICATIONS) }
    }
    return { then ->
        val needed = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            context.checkSelfPermission(POST_NOTIFICATIONS) != PERMISSION_GRANTED
        if (needed) pending = then else then()
    }
}

@Composable
private fun BoxScope.BookmarkRibbon() {
    Icon(
        Icons.Rounded.Bookmark,
        stringResource(R.string.bookmarks),
        Modifier.align(Alignment.TopEnd).padding(end = 14.dp).size(26.dp),
        Look.colors.accent,
    )
}

@Composable
private fun ReaderTopBar(
    state: ReaderState,
    bookmarked: Boolean,
    onBookmark: () -> Unit,
    onSearch: (() -> Unit)?,
    contents: SheetTab,
    onContents: () -> Unit,
    listening: Boolean,
    onListen: (() -> Unit)?,
    rightToLeft: Boolean,
    onDirection: (() -> Unit)?,
) {
    Row(
        Modifier.fillMaxWidth()
            .padding(horizontal = 10.dp, vertical = 6.dp)
            .floating(CircleShape)
            .padding(4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconAction(
            Icons.AutoMirrored.Rounded.ArrowBack,
            stringResource(R.string.back),
            onClick = state.navigator::back,
        )
        Text(
            state.title,
            Modifier.weight(1f)
                .clickable { state.navigator.bookPage(state.viewModel.work, "reader") }
                .padding(horizontal = 10.dp, vertical = 8.dp),
            style = Look.type.label,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        val search = stringResource(R.string.search_book)
        onSearch?.let { IconAction(Icons.Rounded.Search, search, onClick = it) }
        val listen = stringResource(R.string.listen)
        onListen?.let {
            val tint = if (listening) Look.colors.accent else Look.colors.ink
            IconAction(Icons.Rounded.Headphones, listen, tint = tint, onClick = it)
        }
        onDirection?.let {
            IconAction(
                Icons.Rounded.SwapHoriz,
                stringResource(R.string.right_to_left),
                tint = if (rightToLeft) Look.colors.accent else Look.colors.ink,
                onClick = it,
            )
        }
        val mark = if (bookmarked) R.string.remove_bookmark else R.string.add_bookmark
        IconAction(
            if (bookmarked) Icons.Rounded.Bookmark else Icons.Rounded.BookmarkBorder,
            stringResource(mark),
            tint = if (bookmarked) Look.colors.accent else Look.colors.ink,
            onClick = onBookmark,
        )
        val list = Icons.AutoMirrored.Rounded.Toc
        IconAction(list, stringResource(contents.label), onClick = onContents)
    }
}

@Composable
private fun ReaderBottomBar(
    pager: PagerState,
    chapter: String?,
    timeLeft: String?,
    onText: (() -> Unit)?,
    pageDirection: LayoutDirection,
    returnTo: Int?,
    onReturn: () -> Unit,
    onJump: (Int) -> Unit,
) {
    var dragging by rememberSaveable { mutableStateOf<Float?>(null) }
    Column(
        Modifier.dockFrame().padding(horizontal = 14.dp, vertical = 12.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        returnTo?.let { page ->
            val back = stringResource(R.string.back_to_page, page + 1)
            val spaced = Modifier.padding(bottom = 6.dp)
            Tag(back, spaced, icon = Icons.AutoMirrored.Rounded.Undo, onClick = onReturn)
        }
        chapter?.let { Eyebrow(it, color = Look.colors.accent) }
        CompositionLocalProvider(LocalLayoutDirection provides pageDirection) {
            Scrubber(
                value = dragging ?: pager.currentPage.toFloat(),
                onChange = { dragging = it },
                range = 0f..maxOf(1, pager.pageCount - 1).toFloat(),
                onFinished = {
                    dragging?.let { onJump(it.roundToInt()) }
                    dragging = null
                },
            )
        }
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            val shown = (dragging?.roundToInt() ?: pager.currentPage) + 1
            val percent = shown * 100 / maxOf(1, pager.pageCount)
            Hint(stringResource(R.string.percent_read, percent))
            onText?.let {
                val description = stringResource(R.string.text_size)
                val described = Modifier.align(Alignment.CenterEnd)
                    .semantics { contentDescription = description }
                Tag("Aa", described) { it() }
            }
        }
        timeLeft?.let { Hint(it, textAlign = TextAlign.Center) }
    }
}

@Composable
private fun TextSheet(onFontScale: (Float) -> Unit, onDismiss: () -> Unit) {
    val (settings, update) = rememberSettings() ?: return
    Sheet(onDismiss, stringResource(R.string.text_size), padded = false) {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = ScreenPadding - 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            val smaller = stringResource(R.string.smaller_text)
            IconAction(Icons.Rounded.TextDecrease, smaller) { onFontScale(-0.1f) }
            Hint(
                "${(settings.fontScale * 100).roundToInt()} %",
                Modifier.weight(1f),
                textAlign = TextAlign.Center,
            )
            val larger = stringResource(R.string.larger_text)
            IconAction(Icons.Rounded.TextIncrease, larger) { onFontScale(0.1f) }
        }
        OptionChoice(MARGINS, settings.margin, R.string.margins) { value ->
            update { it.copy(margin = value) }
        }
        TypefaceChoice(settings, update)
        OptionChoice(PAGE_COLORS, settings.pageColor, R.string.page_color) { value ->
            update { it.copy(pageColor = value) }
        }
    }
}

private enum class SheetTab(@StringRes val label: Int) {
    Contents(R.string.contents),
    Saved(R.string.saved),
}

private enum class SavedKind(@StringRes val label: Int) {
    Bookmarks(R.string.bookmarks),
    Notes(R.string.notes),
}

@Composable
private fun ContentsSheet(
    chapters: List<Pair<String, Int>>,
    current: Pair<String, Int>?,
    bookmarks: List<Pair<Bookmark, Int>>,
    pageCount: Int,
    notes: (@Composable (onSelect: (Int) -> Unit) -> Unit)?,
    onDismiss: () -> Unit,
    onRemove: (Bookmark) -> Unit,
    onSelect: (Int) -> Unit,
) {
    val listed = chapters.filter { it.second >= 0 }
    val tabs = SheetTab.entries.filter { it != SheetTab.Contents || listed.isNotEmpty() }
    var selected by rememberSaveable { mutableStateOf(tabs.first()) }
    val title = stringResource(selected.label).takeIf { tabs.size == 1 }
    Sheet(onDismiss, title, padded = false, scroll = false) {
        val side = Modifier.padding(horizontal = ScreenPadding)
        if (tabs.size > 1) {
            Segments(tabs, selected, side, { selected = it }) { stringResource(it.label) }
        }
        if (selected == SheetTab.Contents) {
            return@Sheet ChapterList(listed, current, onSelect)
        }
        var kind by rememberSaveable { mutableStateOf(SavedKind.Bookmarks) }
        if (notes != null) {
            Row(
                side.padding(vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                SavedKind.entries.forEach {
                    Tag(stringResource(it.label), selected = it == kind) { kind = it }
                }
            }
        }
        if (notes != null && kind == SavedKind.Notes) return@Sheet notes(onSelect)
        BookmarkList(bookmarks, chapters, pageCount, onRemove, onSelect)
    }
}

@Composable
private fun ChapterList(
    chapters: List<Pair<String, Int>>,
    current: Pair<String, Int>?,
    onSelect: (Int) -> Unit,
) {
    val start = chapters.indexOf(current).coerceAtLeast(0)
    LazyColumn(state = rememberLazyListState(start)) {
        items(chapters) { chapter ->
            val here = chapter == current
            Row(
                Modifier.fillMaxWidth()
                    .clickable { onSelect(chapter.second) }
                    .padding(horizontal = ScreenPadding, vertical = 14.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    chapter.first,
                    Modifier.weight(1f).alignByBaseline(),
                    if (here) Look.colors.accent else Look.colors.ink,
                    style = if (here) Look.type.subhead else Look.type.body,
                )
                PageNumber(chapter.second, Modifier.alignByBaseline())
            }
        }
    }
}

@Composable
fun PageNumber(index: Int, modifier: Modifier = Modifier) =
    Hint("${index + 1}", modifier, Look.colors.faint)

private val Bookmark.key
    get() = "$section:$offset:$page"

@Composable
private fun BookmarkList(
    bookmarks: List<Pair<Bookmark, Int>>,
    chapters: List<Pair<String, Int>>,
    pageCount: Int,
    onRemove: (Bookmark) -> Unit,
    onSelect: (Int) -> Unit,
) {
    if (bookmarks.isEmpty()) {
        val empty = stringResource(R.string.no_bookmarks)
        return EmptyState(Icons.Rounded.BookmarkBorder, empty)
    }
    val sorted = remember(bookmarks) {
        bookmarks.sortedWith(compareBy({ it.second }, { it.first.offset }))
    }
    LazyColumn {
        items(sorted, key = { it.first.key }) { (mark, page) ->
            val title = chapterAt(chapters, page)?.first
                ?: stringResource(R.string.page_of, page + 1, pageCount)
            BookmarkRow(mark, title, page, { onRemove(mark) }) { onSelect(page) }
        }
    }
}

@Composable
private fun BookmarkRow(
    mark: Bookmark,
    title: String,
    page: Int,
    onRemove: () -> Unit,
    onClick: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth()
            .clickable(onClick = onClick)
            .padding(start = ScreenPadding, end = 10.dp)
            .padding(vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Rounded.Bookmark, null, Modifier.size(20.dp), Look.colors.accent)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            val ellipsis = TextOverflow.Ellipsis
            Text(title, style = Look.type.subhead, maxLines = 1, overflow = ellipsis)
            if (mark.excerpt.isNotBlank()) {
                Text(
                    mark.excerpt,
                    color = Look.colors.soft,
                    style = Look.type.note,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        PageNumber(page)
        val remove = stringResource(R.string.remove_bookmark)
        val soft = Look.colors.soft
        IconAction(Icons.Rounded.Close, remove, tint = soft, onClick = onRemove)
    }
}

@Composable
private fun SearchPanel(
    viewModel: ReaderViewModel,
    hits: Hits,
    chapters: List<Pair<String, Int>>,
    pageOf: (Match) -> Int,
    onSelect: (Int) -> Unit,
) {
    val focus = remember { FocusRequester() }
    val keyboard = LocalSoftwareKeyboardController.current
    val needle = viewModel.query.trim()
    val searching = needle.length >= MIN_QUERY && hits.query != needle
    BackHandler(onBack = viewModel::closeSearch)
    LaunchedEffect(Unit) { if (viewModel.query.isEmpty()) focus.requestFocus() }
    Box(Modifier.fillMaxSize().background(Look.colors.paper).blockTouches()) {
        Column(Modifier.imePadding()) {
            Row(
                Modifier.padding(start = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconAction(
                    Icons.AutoMirrored.Rounded.ArrowBack,
                    stringResource(R.string.back),
                    onClick = viewModel::closeSearch,
                )
                SearchField(
                    viewModel.query,
                    onChange = { viewModel.query = it },
                    hint = stringResource(R.string.search_book),
                    modifier = Modifier.weight(1f).focusRequester(focus),
                    onSubmit = { keyboard?.hide() },
                )
            }
            Box(Modifier.fillMaxWidth().height(4.dp)) { if (searching) Meter(null) }
            val none = hits.query == needle && hits.matches.isEmpty()
            val hint = stringResource(R.string.search_book_hint)
            val noMatches = stringResource(R.string.no_matches)
            when {
                needle.length < MIN_QUERY -> EmptyState(Icons.Rounded.Search, hint)
                none -> EmptyState(Icons.Rounded.SearchOff, noMatches)
                else -> SearchResults(hits, chapters, pageOf, onSelect)
            }
        }
    }
}

private fun snippet(match: Match) = buildAnnotatedString {
    append(match.before)
    withStyle(SpanStyle(fontWeight = FontWeight.Bold, background = SEARCH_MATCH)) {
        append(match.text)
    }
    append(match.after)
}

@Composable
private fun SearchResults(
    hits: Hits,
    chapters: List<Pair<String, Int>>,
    pageOf: (Match) -> Int,
    onSelect: (Int) -> Unit,
) {
    val results = remember(hits) { hits.matches.map { it to pageOf(it) } }
    val count = hits.matches.size
    Eyebrow(
        if (count >= MAX_MATCHES) {
            stringResource(R.string.many_matches, MAX_MATCHES)
        } else {
            pluralStringResource(R.plurals.matches, count, count)
        },
        Modifier.padding(horizontal = ScreenPadding, vertical = 10.dp),
    )
    LazyColumn {
        items(results) { (match, page) ->
            Column(
                Modifier.fillMaxWidth()
                    .clickable { onSelect(page) }
                    .padding(horizontal = ScreenPadding, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Eyebrow(
                        chapterAt(chapters, page)?.first.orEmpty(),
                        Modifier.weight(1f),
                        Look.colors.accent,
                    )
                    val number = stringResource(R.string.page_number, page + 1)
                    Hint(number, color = Look.colors.faint)
                }
                Text(
                    snippet(match),
                    style = Look.type.body,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
