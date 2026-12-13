package dev.tn3w.shelf.ui

import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia
import androidx.annotation.StringRes
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.shape.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.*
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.*
import androidx.compose.ui.draw.*
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.*
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.*
import androidx.compose.ui.unit.*
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import coil3.BitmapImage
import coil3.Image
import coil3.compose.AsyncImage
import coil3.imageLoader
import coil3.request.ImageRequest
import coil3.request.SuccessResult
import dev.tn3w.shelf.Navigator
import dev.tn3w.shelf.R
import dev.tn3w.shelf.SimilarKind
import dev.tn3w.shelf.SimilarRoute
import dev.tn3w.shelf.cover.*
import dev.tn3w.shelf.data.*
import dev.tn3w.shelf.sharedCover
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.math.min

val ScreenPadding = 22.dp
private val TileWidth = 118.dp
private val GridTileWidth = 100.dp
private val GlowHeight = 460.dp
private const val TONE_WIDTH = 24
private const val TONE_HEIGHT = 36
private const val MAX_TONES = 600

private val ReadableWidth = 640.dp

fun Modifier.readable() = widthIn(max = ReadableWidth)

@Composable
fun Readable(content: @Composable () -> Unit) =
    Box(Modifier.fillMaxSize(), Alignment.TopCenter) {
        Box(Modifier.readable()) { content() }
    }

val LocalDock = compositionLocalOf { 0.dp }

@OptIn(ExperimentalSharedTransitionApi::class)
val LocalSharedScope = compositionLocalOf<SharedTransitionScope?> { null }
val LocalAnimatedScope = compositionLocalOf<AnimatedVisibilityScope?> { null }

class Hiding(val works: Set<Int> = emptySet(), val hide: (Book) -> Unit = {})

val LocalHiding = compositionLocalOf { Hiding() }

@Composable
private fun curation(
    books: List<Book>?,
    curated: Boolean,
): Pair<List<Book>?, ((Book) -> Unit)?> {
    if (!curated) return books to null
    val hiding = LocalHiding.current
    return books?.filterNot { it.work in hiding.works } to hiding.hide
}

@Composable
fun statusBarHeight() = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()

@Composable
fun bottomSpace(): Dp {
    val bars = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    return bars + LocalDock.current + 28.dp
}

@Composable
fun screenInsets() = PaddingValues(top = statusBarHeight(), bottom = bottomSpace())

@Composable
fun Modifier.glow(): Modifier {
    val colors = Look.colors
    return background(colors.paper).drawBehind {
        val end = GlowHeight.toPx()
        val fade = Brush.verticalGradient(listOf(colors.glow, colors.paper), endY = end)
        drawRect(fade, size = Size(size.width, end))
    }
}

@OptIn(ExperimentalSharedTransitionApi::class)
@Composable
private fun Modifier.sharedCover(key: String?): Modifier {
    val shared = LocalSharedScope.current
    val animated = LocalAnimatedScope.current
    if (key == null || shared == null || animated == null || LocalReducedMotion.current) {
        return this
    }
    return with(shared) {
        sharedElement(rememberSharedContentState(key), animatedVisibilityScope = animated)
    }
}

@Composable
fun StatusScrim() = Box(
    Modifier.fillMaxWidth()
        .windowInsetsTopHeight(WindowInsets.statusBars)
        .clipToBounds()
        .glow(),
)

private val PlaceholderHues =
    listOf(0xFF8C4A2F, 0xFF3F5B73, 0xFF5E6B3A, 0xFF7A3E5C, 0xFF4B4E6D, 0xFF9A6B2F)

private fun placeholderColor(work: Int) = PlaceholderHues[work.mod(PlaceholderHues.size)]

private val tones = mutableStateMapOf<Long, CoverTone>()

private fun toneKey(book: Book) =
    book.work.toLong() shl 32 or book.cover.toUInt().toLong()

private fun toneOf(image: Image) = (image as? BitmapImage)?.bitmap?.let(::toneOf)

fun toneOf(source: Bitmap): CoverTone? {
    val hardware = source.config == Bitmap.Config.HARDWARE
    val readable = if (hardware) source.copy(Bitmap.Config.ARGB_8888, false) else source
    val small = Bitmap.createScaledBitmap(readable, TONE_WIDTH, TONE_HEIGHT, true)
    val pixels = IntArray(TONE_WIDTH * TONE_HEIGHT)
    small.getPixels(pixels, 0, TONE_WIDTH, 0, 0, TONE_WIDTH, TONE_HEIGHT)
    return coverTone(pixels)
}

private suspend fun learnTone(book: Book, image: Image) {
    val key = toneKey(book)
    if (key in tones) return
    val tone = withContext(Dispatchers.Default) {
        runCatching { toneOf(image) }.getOrNull()
    } ?: return
    if (tones.size >= MAX_TONES) tones.clear()
    tones[key] = tone
}

@Composable
fun coverTone(book: Book?): CoverTone? {
    if (book == null) return null
    val fallback = placeholderColor(book.work).toInt()
    return tones[toneKey(book)] ?: CoverTone(fallback, fallback)
}

@Composable
fun learnedCoverTone(book: Book?): CoverTone? {
    val context = LocalContext.current
    val source = book?.let { coverSource(it) }
    LaunchedEffect(source) {
        if (book == null || source == null ||
            toneKey(book) in tones
        ) {
            return@LaunchedEffect
        }
        val request = ImageRequest.Builder(context).data(source).build()
        val result = context.imageLoader.execute(request) as? SuccessResult
        result?.let { learnTone(book, it.image) }
    }
    return coverTone(book)
}

@Composable
private fun coverSource(book: Book): Any? {
    val settings = loadedSettings()
    val viewModel = shelfViewModel()
    val covers by viewModel.library.covers.collectAsStateWithLifecycle(emptyMap())
    val catalogue = viewModel.loaded.collectAsStateWithLifecycle().value?.catalogue
    val online =
        settings?.onlineCovers == true && !settings.isOffline(LocalContext.current)
    val chosen = covers[book.work]
    return when {
        settings == null -> null
        chosen != null -> viewModel.library.coverModel(chosen)
        book.isLocal && book.cover != 0 -> viewModel.library.coverFile(book)
        else -> book.coverUrl("L").takeIf { online } ?: coverRequest(book, catalogue)
    }
}

@Composable
private fun proxiedCover(book: Book, base: String?, pixels: Int): String? {
    if (base == null) return null
    val catalogue = shelfViewModel().loaded.collectAsStateWithLifecycle().value?.catalogue
    val language = remember(book.work, book.language, catalogue) {
        coverLanguage(book, catalogue)
    }
    if (language.isEmpty()) return null
    return proxyCoverUrl(base, language, book.work, pixels)
}

private fun Modifier.bound() = drawWithContent {
    drawContent()
    val spine = size.width * 0.07f
    val shade = Brush.horizontalGradient(
        0f to Color.Black.copy(alpha = 0.2f),
        0.35f to Color.Transparent,
        0.6f to Color.White.copy(alpha = 0.14f),
        1f to Color.Transparent,
        endX = spine,
    )
    drawRect(shade, size = Size(spine, size.height))
}

@Composable
fun BookCover(
    book: Book,
    width: Dp = Dp.Unspecified,
    modifier: Modifier = Modifier,
    sharedKey: String? = null,
    lift: Dp = 3.dp,
    image: Any? = null,
) {
    val settings = loadedSettings()
    val colors = Look.colors
    val offline = settings?.isOffline(LocalContext.current) ?: true
    val scope = rememberCoroutineScope()
    val library = shelfViewModel().library
    val covers by library.covers.collectAsStateWithLifecycle(emptyMap())
    val chosen = covers[book.work]
    var loaded by remember(book.work, book.cover) { mutableStateOf(false) }
    var failed by remember(book.work, book.cover, chosen) { mutableStateOf(false) }
    var direct by remember(book.work, book.cover) { mutableStateOf(false) }
    var alignment by remember(book.work, book.cover) { mutableStateOf(Alignment.Center) }
    val edge = if (colors.plain) colors.line else Color.Transparent
    val description = stringResource(R.string.cover_of, book.title)
    fun learn(image: Image) {
        scope.launch { learnTone(book, image) }
    }
    BoxWithConstraints(
        modifier
            .sharedCover(sharedKey)
            .width(width)
            .aspectRatio(2f / 3f)
            .shadow(if (colors.plain) 0.dp else lift, Corners.cover, clip = false)
            .clip(Corners.cover)
            .background(Color(placeholderColor(book.work)))
            .border(1.dp, edge, Corners.cover)
            .bound(),
    ) {
        if (settings == null) return@BoxWithConstraints
        val own = chosen?.let(library::coverModel)
            ?: image
            ?: library.coverFile(book).takeIf { book.isLocal && book.cover != 0 }
        if (own != null && !failed) {
            AsyncImage(
                model = own,
                contentDescription = description,
                contentScale = ContentScale.Crop,
                onSuccess = { learn(it.result.image) },
                onError = { failed = true },
                modifier = Modifier.fillMaxSize(),
            )
            return@BoxWithConstraints
        }
        val source = book.coverUrl("L")
        if (offline || !settings.onlineCovers || source == null || failed) {
            DrawnCover(book, description, ::learn)
            return@BoxWithConstraints
        }
        val pixels = with(LocalDensity.current) { maxWidth.roundToPx() }
        val base = settings.coverProxyBase()?.takeUnless { direct }
        val proxied = proxiedCover(book, base, pixels)
        if (!loaded) CoverPlaceholder(book)
        AsyncImage(
            model = proxied ?: source,
            contentDescription = description,
            contentScale = ContentScale.Crop,
            alignment = alignment,
            onSuccess = {
                loaded = true
                alignment = frontCover(it.painter.intrinsicSize)
                learn(it.result.image)
            },
            onError = { if (proxied != null) direct = true else failed = true },
            modifier = Modifier.fillMaxSize(),
        )
    }
}

fun coverLanguage(book: Book, catalogue: Catalogue?) = book.language.ifEmpty {
    catalogue?.language?.takeIf { catalogue.locate(book.work) != null }.orEmpty()
}

fun coverRequest(book: Book, catalogue: Catalogue?): CoverRequest {
    val tags = book.tags.ifEmpty {
        catalogue?.facts(book.work)?.tags?.toList().orEmpty()
    }
    val slugs = tags.mapNotNull { catalogue?.tags?.getOrNull(it)?.slug }
    return CoverRequest(book.work, book.title, book.author, slugs)
}

fun frontCoverBias(width: Float, height: Float): Float {
    if (width <= height) return 0f
    val spread = width / height * 1.5f
    return min(1f, 0.5f * spread / (spread - 1f))
}

fun frontCover(size: Size) = BiasAlignment(frontCoverBias(size.width, size.height), 0f)

private fun initials(name: String) = name
    .split(" ")
    .mapNotNull { it.firstOrNull()?.uppercaseChar() }
    .take(2)
    .joinToString("")

@Composable
fun AuthorAvatar(author: Author, size: Dp, modifier: Modifier = Modifier) {
    val settings = loadedSettings()
    val colors = Look.colors
    val offline = settings?.isOffline(LocalContext.current) ?: true
    var loaded by remember(author.number) { mutableStateOf(false) }
    var direct by remember(author.number) { mutableStateOf(false) }
    val small = size < 64.dp
    Box(
        modifier.size(size).surface(CircleShape, colors.wash),
        contentAlignment = Alignment.Center,
    ) {
        if (!loaded) {
            val style = if (small) Look.type.label else Look.type.title
            Text(initials(author.name), color = colors.ink, style = style)
        }
        if (settings == null || offline || !settings.onlineCovers) return@Box
        val pixels = with(LocalDensity.current) { size.roundToPx() }
        val proxied = settings.coverProxyBase()
            ?.takeUnless { direct }
            ?.let { proxyPhotoUrl(it, author, pixels) }
        AsyncImage(
            model = proxied ?: author.photoUrl(if (small) "S" else "M"),
            contentDescription = author.name,
            contentScale = ContentScale.Crop,
            onSuccess = { loaded = true },
            onError = { if (proxied != null) direct = true },
            modifier = Modifier.fillMaxSize(),
        )
    }
}

@Composable
private fun DrawnCover(book: Book, description: String, onShown: (Image) -> Unit) {
    val catalogue = shelfViewModel().loaded.collectAsStateWithLifecycle().value?.catalogue
    val request = remember(book.work, book.title, book.author, book.tags, catalogue) {
        coverRequest(book, catalogue)
    }
    AsyncImage(
        model = request,
        contentDescription = description,
        contentScale = ContentScale.Crop,
        onSuccess = { onShown(it.result.image) },
        modifier = Modifier.fillMaxSize(),
    )
}

@Composable
private fun CoverPlaceholder(book: Book) {
    val sheen = Brush.verticalGradient(listOf(Color.White.copy(0.14f), Color.Transparent))
    Column(
        Modifier.fillMaxSize().background(sheen).padding(10.dp),
        verticalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            book.title,
            color = Color.White,
            style = Look.type.heading.copy(fontSize = 13.sp, lineHeight = 16.sp),
            maxLines = 5,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            book.author,
            color = Color.White.copy(alpha = 0.8f),
            style = Look.type.eyebrow.copy(letterSpacing = 0.em),
            maxLines = 2,
        )
    }
}

@Composable
fun Hint(
    text: String,
    modifier: Modifier = Modifier,
    color: Color = Look.colors.soft,
    textAlign: TextAlign? = null,
) = Text(text, modifier, color, style = Look.type.note, textAlign = textAlign)

@Composable
fun LargeTitle(text: String, action: @Composable RowScope.() -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth()
            .padding(start = ScreenPadding, end = 10.dp, top = 28.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            text,
            Modifier.weight(1f),
            style = Look.type.display,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        action()
    }
}

@Composable
fun SectionHeader(title: String, subtitle: String? = null, onMore: (() -> Unit)? = null) {
    val clickable = if (onMore == null) Modifier else Modifier.clickable(onClick = onMore)
    Row(
        Modifier.fillMaxWidth()
            .then(clickable)
            .padding(start = ScreenPadding, end = 14.dp, top = 36.dp, bottom = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            val ellipsis = TextOverflow.Ellipsis
            Text(title, style = Look.type.heading, maxLines = 2, overflow = ellipsis)
            subtitle?.let { Hint(it, Modifier.padding(top = 2.dp)) }
        }
        val more = stringResource(R.string.show_all)
        onMore?.let { Pill(more, kind = PillKind.Bare, onClick = it) }
    }
}

class Selection(private val state: MutableState<List<Int>>) {
    val works get() = state.value
    val active get() = works.isNotEmpty()

    operator fun contains(book: Book) = book.work in works

    fun toggle(book: Book) {
        state.value = if (book in this) works - book.work else works + book.work
    }

    fun clear() {
        state.value = emptyList()
    }
}

@Composable
fun rememberSelection() = Selection(rememberSaveable { mutableStateOf(emptyList<Int>()) })

@OptIn(ExperimentalFoundationApi::class)
private fun Modifier.bookClicks(
    book: Book,
    selection: Selection?,
    onOpen: () -> Unit,
    onLongClick: (() -> Unit)? = null,
) = combinedClickable(
    onClick = { if (selection?.active == true) selection.toggle(book) else onOpen() },
    onLongClick = selection?.let { { it.toggle(book) } } ?: onLongClick,
).semantics { if (selection?.active == true) selected = book in selection }

@Composable
fun SelectableTitle(
    text: String,
    selection: Selection,
    navigator: Navigator,
    selectionActions: @Composable RowScope.() -> Unit = {},
    action: @Composable RowScope.() -> Unit = {},
) {
    if (!selection.active) return LargeTitle(text, action)
    SelectionBar(selection, navigator, selectionActions)
}

@Composable
private fun SelectionBar(
    selection: Selection,
    navigator: Navigator,
    actions: @Composable RowScope.() -> Unit,
) {
    BackHandler(onBack = selection::clear)
    val count = selection.works.size
    val colors = Look.colors
    Row(
        Modifier.fillMaxWidth()
            .padding(start = 12.dp, end = 12.dp, top = 28.dp, bottom = 10.dp)
            .surface(CircleShape, colors.wash)
            .padding(horizontal = 4.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val clear = stringResource(R.string.clear)
        IconAction(Icons.Rounded.Close, clear, onClick = selection::clear)
        Text(
            pluralStringResource(R.plurals.selected_count, count, count),
            Modifier.weight(1f).padding(start = 4.dp),
            style = Look.type.subhead,
            maxLines = 1,
        )
        actions()
        Pill(stringResource(R.string.find_similar), kind = PillKind.Bare) {
            navigator.similar(SimilarRoute(SimilarKind.Books, selection.works))
            selection.clear()
        }
    }
}

@Composable
private fun BookTile(
    book: Book,
    origin: String,
    onOpen: (Book, String) -> Unit,
    modifier: Modifier = Modifier.width(TileWidth),
    shared: Boolean = true,
    onDismiss: ((Book) -> Unit)? = null,
    selection: Selection? = null,
    detail: String = book.author,
) {
    var menu by rememberSaveable { mutableStateOf(false) }
    val showMenu = onDismiss?.let { { menu = true } }
    Column(modifier.bookClicks(book, selection, { onOpen(book, origin) }, showMenu)) {
        Box {
            BookCover(
                book,
                modifier = Modifier.fillMaxWidth(),
                sharedKey = "$origin-${book.work}".takeIf { shared },
            )
            if (selection?.contains(book) == true) {
                Check(true, Modifier.align(Alignment.TopEnd).padding(6.dp))
            }
            ReadyBadge(book, Modifier.align(Alignment.BottomEnd).padding(6.dp))
        }
        Text(
            book.title,
            Modifier.padding(top = 10.dp),
            style = Look.type.label,
            minLines = 2,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            detail,
            color = Look.colors.soft,
            style = Look.type.note,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
    if (!menu || onDismiss == null) return
    Sheet({ menu = false }, book.title, book.author, padded = false) {
        OptionRow(stringResource(R.string.not_for_me), icon = Icons.Rounded.Block) {
            menu = false
            onDismiss(book)
        }
    }
}

@Composable
private fun BookRow(
    books: List<Book>?,
    origin: String,
    onOpen: (Book, String) -> Unit,
    shared: Boolean = true,
    curated: Boolean = true,
) {
    val (shown, onDismiss) = curation(books, curated)
    LazyRow(
        contentPadding = PaddingValues(horizontal = ScreenPadding),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
        userScrollEnabled = shown != null,
    ) {
        if (shown == null) {
            items(6) { SkeletonTile() }
            return@LazyRow
        }
        items(shown, key = { it.work }) {
            Box(Modifier.animateItem()) {
                BookTile(it, origin, onOpen, shared = shared, onDismiss = onDismiss)
            }
        }
    }
}

@Composable
fun BookSection(
    title: String,
    books: List<Book>?,
    origin: String,
    onOpen: (Book, String) -> Unit,
    subtitle: String? = null,
    onMore: (() -> Unit)? = null,
    shared: Boolean = true,
    curated: Boolean = true,
) {
    if (curation(books, curated).first?.isEmpty() == true) return
    SectionHeader(title, subtitle, onMore)
    BookRow(books, origin, onOpen, shared, curated)
}

@Composable
private fun SkeletonTile(modifier: Modifier = Modifier.width(TileWidth)) {
    val color = Look.colors.sunken
    val reduced = LocalReducedMotion.current
    val pulse = rememberInfiniteTransition().animateFloat(
        initialValue = 0.4f,
        targetValue = 0.9f,
        animationSpec = infiniteRepeatable(tween(900), RepeatMode.Reverse),
    )
    Column(modifier.graphicsLayer { alpha = if (reduced) 0.7f else pulse.value }) {
        Box(
            Modifier.fillMaxWidth()
                .aspectRatio(2f / 3f)
                .clip(Corners.cover)
                .background(color),
        )
        Spacer(Modifier.size(10.dp))
        Box(Modifier.fillMaxWidth(0.8f).height(12.dp).background(color, CircleShape))
        Spacer(Modifier.size(6.dp))
        Box(Modifier.fillMaxWidth(0.5f).height(10.dp).background(color, CircleShape))
    }
}

@Composable
fun ratingLabel(book: Book): String? {
    val locale = LocalConfiguration.current.locales[0]
    return book.popularity
        ?.takeIf { it.ratings > 0 }
        ?.let { "★ ${String.format(locale, "%.1f", it.rating)}" }
}

@Composable
fun BookListItem(
    book: Book,
    origin: String,
    shared: Boolean = true,
    detail: String? = null,
    selection: Selection? = null,
    onOpen: (Book, String) -> Unit,
) {
    Row(
        Modifier.fillMaxWidth()
            .bookClicks(book, selection, { onOpen(book, origin) })
            .padding(horizontal = ScreenPadding, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            BookCover(book, 52.dp, sharedKey = "$origin-${book.work}".takeIf { shared })
            ReadyBadge(book, Modifier.align(Alignment.BottomEnd).padding(3.dp), 16.dp)
        }
        Column(Modifier.padding(start = 16.dp).weight(1f)) {
            Text(
                book.title,
                style = Look.type.subhead,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            Hint(
                detail ?: listOfNotNull(
                    book.author,
                    book.year.takeIf { it > 0 }?.toString(),
                    ratingLabel(book),
                ).joinToString(" · "),
                Modifier.padding(top = 2.dp),
            )
        }
        if (selection?.contains(book) == true) Check(true)
    }
}

@Composable
private fun ReadyBadge(book: Book, modifier: Modifier, size: Dp = 22.dp) {
    val readable by shelfViewModel().readable.collectAsStateWithLifecycle()
    if (readable?.contains(book.work) != true) return
    val colors = Look.colors
    Icon(
        Icons.Rounded.DownloadDone,
        stringResource(R.string.ready_to_read),
        modifier.size(size).background(colors.accent, CircleShape).padding(size / 7),
        colors.onAccent,
    )
}

@Composable
fun EmptyState(icon: ImageVector, text: String) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 40.dp, vertical = 56.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Icon(icon, null, Modifier.size(36.dp), Look.colors.faint)
        val center = TextAlign.Center
        Text(text, color = Look.colors.soft, style = Look.type.body, textAlign = center)
    }
}

@Composable
fun EmptyAction(icon: ImageVector, text: String, action: String, onClick: () -> Unit) {
    Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        EmptyState(icon, text)
        Pill(action, kind = PillKind.Line, onClick = onClick)
    }
}

@Composable
fun NoCatalogue(onSettings: () -> Unit) = EmptyAction(
    Icons.Rounded.CloudOff,
    stringResource(R.string.no_catalogue),
    stringResource(R.string.open_settings),
    onSettings,
)

private const val VARIANT_COLUMNS = 3

class CoverChoices(
    val variants: suspend () -> List<String>,
    val chosen: String?,
    val onVariant: (String?) -> Unit,
)

@Composable
fun EditableCover(
    title: String,
    author: String,
    onPicked: (Uri) -> Unit,
    modifier: Modifier = Modifier,
    choices: CoverChoices? = null,
    changing: Boolean = choices != null,
    cover: @Composable () -> Unit,
) {
    var choosing by rememberSaveable { mutableStateOf(false) }
    val label = if (changing) R.string.change_cover else R.string.add_cover
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        Box(
            Modifier.clickable(onClickLabel = stringResource(R.string.choose_cover)) {
                choosing = true
            },
        ) { cover() }
        Pill(stringResource(label), kind = PillKind.Bare) { choosing = true }
    }
    if (choosing) CoverSheet(title, author, choices, { choosing = false }, onPicked)
}

@Composable
private fun CoverSheet(
    title: String,
    author: String,
    choices: CoverChoices?,
    onDismiss: () -> Unit,
    onPicked: (Uri) -> Unit,
) {
    fun pick(uri: Uri) {
        onDismiss()
        onPicked(uri)
    }
    val context = LocalContext.current
    val picker = rememberLauncherForActivityResult(PickVisualMedia()) { picked ->
        picked?.let(::pick)
    }
    val shared by sharedCover.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { sharedCover.value = null }
    LaunchedEffect(shared) {
        val image = shared ?: return@LaunchedEffect
        sharedCover.value = null
        pick(image)
    }
    Sheet(onDismiss, stringResource(R.string.choose_cover)) {
        Hint(stringResource(R.string.cover_search_hint))
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Pill(stringResource(R.string.search_web_cover), Modifier.weight(1f)) {
                val search = coverSearchUri(title, author)
                context.startActivity(Intent(Intent.ACTION_VIEW, search))
            }
            Pill(
                stringResource(R.string.cover_from_files),
                Modifier.weight(1f),
                kind = PillKind.Line,
            ) { picker.launch(PickVisualMediaRequest(PickVisualMedia.ImageOnly)) }
        }
        choices?.let { CoverVariants(it, title, onDismiss) }
    }
}

@Composable
private fun CoverVariants(choices: CoverChoices, title: String, onDismiss: () -> Unit) {
    fun choose(variant: String?) {
        onDismiss()
        choices.onVariant(variant)
    }
    val variants by produceState<List<String>?>(null) { value = choices.variants() }
    var broken by remember { mutableStateOf(emptySet<String>()) }
    val shown = variants.orEmpty() - broken
    if (choices.chosen != null) {
        Pill(
            stringResource(R.string.original_cover),
            Modifier.fillMaxWidth(),
            kind = PillKind.Line,
        ) { choose(null) }
    }
    if (variants == null) Hint(stringResource(R.string.cover_variants_loading))
    shown.chunked(VARIANT_COLUMNS).forEach { row ->
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            row.forEach { variant ->
                val selected = variant == choices.chosen
                CoverVariant(variant, title, selected, { broken += variant }) {
                    choose(variant)
                }
            }
            repeat(VARIANT_COLUMNS - row.size) { Spacer(Modifier.weight(1f)) }
        }
    }
}

@Composable
private fun RowScope.CoverVariant(
    url: String,
    title: String,
    selected: Boolean,
    onBroken: () -> Unit,
    onClick: () -> Unit,
) {
    val edge = if (selected) Look.colors.accent else Color.Transparent
    AsyncImage(
        model = url,
        contentDescription = stringResource(R.string.cover_of, title),
        contentScale = ContentScale.Crop,
        onError = { onBroken() },
        onSuccess = { if (it.painter.intrinsicSize.width < 2f) onBroken() },
        modifier = Modifier.weight(1f)
            .aspectRatio(2f / 3f)
            .clip(Corners.cover)
            .background(Look.colors.line)
            .border(2.dp, edge, Corners.cover)
            .clickable(onClick = onClick),
    )
}

private fun coverSearchUri(title: String, author: String): Uri {
    val query = listOf(title, author, "book cover").filter(String::isNotBlank)
    return Uri.parse("https://duckduckgo.com/").buildUpon()
        .appendQueryParameter("q", query.joinToString(" "))
        .appendQueryParameter("iax", "images")
        .appendQueryParameter("ia", "images")
        .build()
}

@Composable
fun FilterRow(chips: @Composable RowScope.() -> Unit) = Row(
    Modifier.fillMaxWidth()
        .padding(bottom = 4.dp)
        .horizontalScroll(rememberScrollState())
        .padding(horizontal = ScreenPadding),
    horizontalArrangement = Arrangement.spacedBy(8.dp),
    verticalAlignment = Alignment.CenterVertically,
    content = chips,
)

@Composable
fun FilterChip(active: Boolean, onClick: () -> Unit) = Tag(
    stringResource(R.string.filter),
    selected = active,
    icon = Icons.Rounded.Tune,
    onClick = onClick,
)

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun <T> ChoiceGroup(
    title: String,
    options: List<Pair<String, T>>,
    current: T?,
    onSelect: (T) -> Unit,
) {
    Eyebrow(title, Modifier.padding(top = 6.dp))
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        options.forEach { (label, value) ->
            Tag(label, selected = value == current) { onSelect(value) }
        }
    }
}

@Composable
fun <T : Any> FilterMenuChip(
    name: String,
    options: List<Pair<String, T>>,
    current: T?,
    onSelect: (T?) -> Unit,
) {
    var open by rememberSaveable { mutableStateOf(false) }
    val label = options.firstOrNull { it.second == current }?.first
    val icon = if (label == null) Icons.Rounded.ExpandMore else Icons.Rounded.Close
    Tag(label ?: name, selected = label != null, icon = icon) {
        if (label == null) open = true else onSelect(null)
    }
    if (open) OptionSheet(name, options, current, { open = false }, onSelect = onSelect)
}

@Composable
fun ShelfPicker(
    selected: Shelf?,
    modifier: Modifier = Modifier,
    onSelect: (Shelf) -> Unit,
) = Segments(Shelf.entries, selected, modifier, onSelect) { stringResource(it.label) }

@Composable
fun PackAction(
    label: String,
    download: Download?,
    state: PackState,
    offline: Boolean,
    onDownload: () -> Unit,
    onRemove: () -> Unit,
    onPause: (() -> Unit)? = null,
) {
    if (download is Download.Running) {
        return DownloadRing(download.progress, label, onPause)
    }
    val remove = PackButton(Icons.Rounded.DeleteOutline, R.string.remove_pack, onRemove)
        .takeIf { state != PackState.Available }
    val action = when {
        offline -> remove

        download is Download.Failed ->
            PackButton(Icons.Rounded.ErrorOutline, R.string.retry_item, onDownload)

        download is Download.Paused ->
            PackButton(Icons.Rounded.Download, R.string.resume_item, onDownload)

        state == PackState.Available ->
            PackButton(Icons.Rounded.Download, R.string.download_item, onDownload)

        state == PackState.Update ->
            PackButton(Icons.Rounded.Update, R.string.update_pack, onDownload)

        else -> remove
    } ?: return Box(Modifier.size(LocalTouchTarget.current))
    val tint = if (action === remove) Look.colors.faint else Look.colors.accent
    IconAction(
        action.icon, stringResource(action.label, label), tint = tint,
        onClick = action.onClick,
    )
}

@Composable
private fun DownloadRing(value: Float, label: String, onPause: (() -> Unit)?) {
    val progress by animateFloatAsState(value)
    val pause = onPause?.let { Modifier.clip(CircleShape).clickable(onClick = it) }
    Box(
        Modifier.size(LocalTouchTarget.current).then(pause ?: Modifier),
        contentAlignment = Alignment.Center,
    ) {
        Ring(progress, size = 28.dp)
        if (onPause == null) return@Box
        val pause = stringResource(R.string.pause_item, label)
        Icon(Icons.Rounded.Pause, pause, Modifier.size(14.dp))
    }
}

private class PackButton(
    val icon: ImageVector,
    @StringRes val label: Int,
    val onClick: () -> Unit,
)

@Composable
fun BackBar(
    onBack: () -> Unit,
    title: String = "",
    actions: @Composable RowScope.() -> Unit = {},
) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        IconAction(
            Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.back),
            onClick = onBack,
        )
        Text(
            title,
            Modifier.weight(1f).padding(horizontal = 6.dp),
            style = Look.type.heading,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        actions()
    }
}

@Composable
private fun TileGrid(content: LazyGridScope.() -> Unit) = LazyVerticalGrid(
    columns = GridCells.Adaptive(GridTileWidth),
    contentPadding = PaddingValues(ScreenPadding, 14.dp, ScreenPadding, bottomSpace()),
    horizontalArrangement = Arrangement.spacedBy(14.dp),
    verticalArrangement = Arrangement.spacedBy(22.dp),
    content = content,
)

private fun LazyGridScope.skeletonTiles() =
    items(12) { SkeletonTile(Modifier.fillMaxWidth()) }

private fun LazyGridScope.bookTiles(
    books: List<Book>,
    origin: String,
    onOpen: (Book, String) -> Unit,
    selection: Selection? = null,
    onDismiss: ((Book) -> Unit)? = null,
    detail: (Book) -> String = Book::author,
) = items(books, key = { it.work }) {
    val modifier = Modifier.fillMaxWidth().animateItem()
    BookTile(
        it, origin, onOpen, modifier,
        onDismiss = onDismiss, selection = selection, detail = detail(it),
    )
}

@Composable
fun BookGrid(
    books: List<Book>?,
    origin: String,
    onOpen: (Book, String) -> Unit,
    selection: Selection? = null,
    header: LazyGridScope.() -> Unit = {},
    footer: LazyGridScope.() -> Unit = {},
    curated: Boolean = true,
) {
    val (shown, onDismiss) = curation(books, curated)
    TileGrid {
        header()
        if (shown == null) skeletonTiles()
        shown?.let { bookTiles(it, origin, onOpen, selection, onDismiss) }
        footer()
    }
}

@Composable
fun GroupedBookGrid(
    groups: List<AuthorGroup>?,
    origin: String,
    onOpen: (Book, String) -> Unit,
    onSeries: (Int) -> Unit,
    header: LazyGridScope.() -> Unit = {},
    footer: LazyGridScope.() -> Unit = {},
) {
    val hiding = LocalHiding.current
    TileGrid { groupedTiles(groups, origin, onOpen, onSeries, hiding, header, footer) }
}

@Composable
private fun GroupHeader(group: AuthorGroup, onSeries: (Int) -> Unit) {
    Row(Modifier.padding(top = 18.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(
            group.series ?: stringResource(R.string.other_books),
            Modifier.weight(1f),
            style = Look.type.heading,
        )
        if (group.series == null) return
        val more = stringResource(R.string.show_all)
        Pill(more, Modifier.offset(x = 8.dp), kind = PillKind.Bare) {
            onSeries(group.books.first().work)
        }
    }
}

private fun LazyGridScope.groupedTiles(
    groups: List<AuthorGroup>?,
    origin: String,
    onOpen: (Book, String) -> Unit,
    onSeries: (Int) -> Unit,
    hiding: Hiding,
    header: LazyGridScope.() -> Unit,
    footer: LazyGridScope.() -> Unit,
) {
    header()
    if (groups == null) return skeletonTiles()
    val labelled = groups.size > 1 || groups.firstOrNull()?.series != null
    groups.forEach { group ->
        if (labelled) fullWidth { GroupHeader(group, onSeries) }
        val shown = group.books.filterNot { it.work in hiding.works }
        bookTiles(shown, origin, onOpen, onDismiss = hiding.hide) {
            if (it.year > 0) "${it.year}" else ""
        }
    }
    footer()
}

fun LazyGridScope.fullWidth(content: @Composable () -> Unit) =
    item(span = { GridItemSpan(maxLineSpan) }) { content() }

private fun Modifier.bleed(padding: Dp) = layout { measurable, constraints ->
    val extra = padding.roundToPx() * 2
    val wider = constraints.copy(maxWidth = constraints.maxWidth + extra)
    val placeable = measurable.measure(wider)
    layout(constraints.maxWidth, placeable.height) { placeable.place(-extra / 2, 0) }
}

fun LazyGridScope.fullBleed(content: @Composable () -> Unit) =
    fullWidth { Column(Modifier.bleed(ScreenPadding)) { content() } }
