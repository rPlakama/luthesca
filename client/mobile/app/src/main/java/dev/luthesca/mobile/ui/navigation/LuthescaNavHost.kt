package dev.luthesca.mobile.ui.navigation

import androidx.compose.animation.AnimatedContentTransitionScope
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Archive
import androidx.compose.material.icons.rounded.CollectionsBookmark
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.adaptive.currentWindowAdaptiveInfo
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffold
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteScaffoldDefaults
import androidx.compose.material3.adaptive.navigationsuite.NavigationSuiteType
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.IntOffset
import androidx.navigation.NavBackStackEntry
import androidx.navigation.NavType
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.rememberNavController
import androidx.navigation.navArgument
import dev.luthesca.mobile.core.network.dto.WorkSummaryDto
import dev.luthesca.mobile.feature.ao3.Ao3Screen
import dev.luthesca.mobile.feature.ao3.Ao3WorkDetailScreen
import dev.luthesca.mobile.feature.connect.ConnectScreen
import dev.luthesca.mobile.feature.detail.SeriesDetailScreen
import dev.luthesca.mobile.feature.detail.WorkDetailScreen
import dev.luthesca.mobile.feature.home.HomeScreen
import dev.luthesca.mobile.feature.library.LibraryScreen
import dev.luthesca.mobile.feature.more.BookmarksScreen
import dev.luthesca.mobile.feature.more.CollectionDetailScreen
import dev.luthesca.mobile.feature.more.CollectionsScreen
import dev.luthesca.mobile.feature.more.HistoryScreen
import dev.luthesca.mobile.feature.more.LikesScreen
import dev.luthesca.mobile.feature.more.MoreScreen
import dev.luthesca.mobile.feature.more.SettingsScreen
import dev.luthesca.mobile.feature.reader.manga.MangaReaderScreen
import dev.luthesca.mobile.feature.reader.novel.NovelReaderScreen
import dev.luthesca.mobile.feature.search.SearchScreen
import dev.luthesca.mobile.feature.translations.TranslationsScreen

private enum class TopDestination(
    val route: String,
    val label: String,
    val icon: ImageVector,
) {
    HOME("home", "Home", Icons.Rounded.Home),
    LIBRARY("library", "Library", Icons.Rounded.CollectionsBookmark),
    AO3("ao3", "AO3", Icons.Rounded.Archive),
    SEARCH("search", "Search", Icons.Rounded.Search),
    MORE("more", "More", Icons.Rounded.MoreHoriz),
}

private val topLevelRouteSet = TopDestination.entries.map { it.route }.toSet()

private fun isTopLevelTransition(scope: AnimatedContentTransitionScope<NavBackStackEntry>): Boolean =
    scope.initialState.destination.route in topLevelRouteSet &&
        scope.targetState.destination.route in topLevelRouteSet

@Composable
fun LuthescaAppShell(
    isConnected: Boolean,
    ao3Enabled: Boolean = false,
) {
    val navController = rememberNavController()
    val backStackEntry by navController.currentBackStackEntryAsState()
    val currentRoute = backStackEntry?.destination?.route

    var selectedLibraryId by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingSearchQuery by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingAo3Tag by rememberSaveable { mutableStateOf<String?>(null) }

    val visibleDestinations = remember(ao3Enabled) {
        if (ao3Enabled) {
            TopDestination.entries
        } else {
            TopDestination.entries.filter { it != TopDestination.AO3 }
        }
    }

    val startDestination = if (isConnected) TopDestination.HOME.route else "connect"
    val showTopLevelNav = visibleDestinations.any { it.route == currentRoute }

    val adaptiveLayoutType = NavigationSuiteScaffoldDefaults.calculateFromAdaptiveInfo(
        currentWindowAdaptiveInfo(),
    )
    val layoutType = if (showTopLevelNav) adaptiveLayoutType else NavigationSuiteType.None

    val spatialSpec = MaterialTheme.motionScheme.defaultSpatialSpec<IntOffset>()
    val effectsSpec = MaterialTheme.motionScheme.defaultEffectsSpec<Float>()
    val fastEffectsSpec = MaterialTheme.motionScheme.fastEffectsSpec<Float>()

    fun openWorkReader(work: WorkSummaryDto) {
        if (work.isFixedPage) {
            navController.navigate("reader/manga/${work.id}?page=${work.progress?.pageIdx ?: 0}")
        } else {
            navController.navigate("reader/novel/${work.id}?chapter=${work.progress?.chapterIdx ?: 1}")
        }
    }

    // Keep NavHost in a single stable slot (never conditionally swapped) so M3 transitions play smoothly!
    NavigationSuiteScaffold(
        layoutType = layoutType,
        navigationSuiteItems = {
            visibleDestinations.forEach { dest ->
                item(
                    selected = currentRoute == dest.route,
                    onClick = {
                        if (currentRoute != dest.route) {
                            navController.navigate(dest.route) {
                                popUpTo(TopDestination.HOME.route) { saveState = true }
                                launchSingleTop = true
                                restoreState = true
                            }
                        }
                    },
                    icon = { Icon(dest.icon, contentDescription = dest.label) },
                    label = { Text(dest.label) },
                )
            }
        },
    ) {
        NavHost(
            navController = navController,
            startDestination = startDestination,
            enterTransition = {
                if (isTopLevelTransition(this)) {
                    fadeIn(animationSpec = fastEffectsSpec)
                } else {
                    slideInHorizontally(animationSpec = spatialSpec) { it / 5 } +
                        fadeIn(animationSpec = effectsSpec)
                }
            },
            exitTransition = {
                if (isTopLevelTransition(this)) {
                    fadeOut(animationSpec = fastEffectsSpec)
                } else {
                    slideOutHorizontally(animationSpec = spatialSpec) { -it / 6 } +
                        fadeOut(animationSpec = fastEffectsSpec)
                }
            },
            popEnterTransition = {
                if (isTopLevelTransition(this)) {
                    fadeIn(animationSpec = fastEffectsSpec)
                } else {
                    slideInHorizontally(animationSpec = spatialSpec) { -it / 6 } +
                        fadeIn(animationSpec = effectsSpec)
                }
            },
            popExitTransition = {
                if (isTopLevelTransition(this)) {
                    fadeOut(animationSpec = fastEffectsSpec)
                } else {
                    slideOutHorizontally(animationSpec = spatialSpec) { it / 5 } +
                        fadeOut(animationSpec = fastEffectsSpec)
                }
            },
        ) {
            composable("connect") {
                ConnectScreen(
                    onConnected = {
                        navController.navigate(TopDestination.HOME.route) {
                            popUpTo("connect") { inclusive = true }
                        }
                    },
                )
            }

            composable(TopDestination.HOME.route) {
                HomeScreen(
                    onOpenWork = { id -> navController.navigate("work/$id") },
                    onResumeWork = ::openWorkReader,
                    onSelectLibrary = { libId ->
                        selectedLibraryId = libId
                        navController.navigate(TopDestination.LIBRARY.route) {
                            popUpTo(TopDestination.HOME.route) { saveState = true }
                            launchSingleTop = true
                            restoreState = true
                        }
                    },
                    onOpenAo3Work = { id -> navController.navigate("ao3/work/$id") },
                    onResumeAo3Work = { id, ch -> navController.navigate("reader/ao3/$id?chapter=$ch") },
                )
            }

            composable(TopDestination.LIBRARY.route) {
                LibraryScreen(
                    initialLibraryId = selectedLibraryId,
                    onOpenWork = { id -> navController.navigate("work/$id") },
                    onOpenSeries = { id -> navController.navigate("series/$id") },
                )
            }

            composable(TopDestination.AO3.route) {
                Ao3Screen(
                    onOpenAo3Work = { id -> navController.navigate("ao3/work/$id") },
                    onResumeAo3Work = { id, ch -> navController.navigate("reader/ao3/$id?chapter=$ch") },
                    initialTag = pendingAo3Tag,
                    onConsumeInitialTag = { pendingAo3Tag = null },
                )
            }

            composable(TopDestination.SEARCH.route) {
                SearchScreen(
                    initialQuery = pendingSearchQuery,
                    ao3Enabled = ao3Enabled,
                    onConsumeInitialQuery = { pendingSearchQuery = null },
                    onOpenWork = { id -> navController.navigate("work/$id") },
                    onOpenSeries = { id -> navController.navigate("series/$id") },
                    onOpenAo3Work = { id -> navController.navigate("ao3/work/$id") },
                )
            }

            composable(TopDestination.MORE.route) {
                MoreScreen(
                    onOpenLikes = { navController.navigate("likes") },
                    onOpenBookmarks = { navController.navigate("bookmarks") },
                    onOpenCollections = { navController.navigate("collections") },
                    onOpenHistory = { navController.navigate("history") },
                    onOpenTranslations = { navController.navigate("translations") },
                    onOpenSettings = { navController.navigate("settings") },
                )
            }

            composable("work/{workId}") { entry ->
                val workId = entry.arguments?.getString("workId").orEmpty()
                WorkDetailScreen(
                    workId = workId,
                    onBack = { navController.popBackStack() },
                    onOpenSeries = { sid -> navController.navigate("series/$sid") },
                    onSearchTag = { query ->
                        pendingSearchQuery = query
                        navController.navigate(TopDestination.SEARCH.route) {
                            launchSingleTop = true
                        }
                    },
                    onOpenMangaReader = { id, page ->
                        navController.navigate("reader/manga/$id?page=$page")
                    },
                    onOpenNovelReader = { id, chapter, preferOriginal ->
                        navController.navigate("reader/novel/$id?chapter=$chapter&original=$preferOriginal")
                    },
                )
            }

            composable("ao3/work/{workId}") { entry ->
                val workId = entry.arguments?.getString("workId").orEmpty()
                Ao3WorkDetailScreen(
                    workId = workId,
                    onBack = { navController.popBackStack() },
                    onOpenAo3Reader = { id, chapter, preferOriginal ->
                        navController.navigate("reader/ao3/$id?chapter=$chapter&original=$preferOriginal")
                    },
                    onBrowseAo3Tag = { tag ->
                        pendingAo3Tag = tag
                        navController.navigate(TopDestination.AO3.route) {
                            popUpTo(TopDestination.HOME.route) { saveState = true }
                            launchSingleTop = true
                            restoreState = true
                        }
                    },
                )
            }

            composable("series/{seriesId}") { entry ->
                val seriesId = entry.arguments?.getString("seriesId").orEmpty()
                SeriesDetailScreen(
                    seriesId = seriesId,
                    onBack = { navController.popBackStack() },
                    onOpenWork = { id -> navController.navigate("work/$id") },
                    onResumeWork = ::openWorkReader,
                    onSearchTag = { query ->
                        pendingSearchQuery = query
                        navController.navigate(TopDestination.SEARCH.route) {
                            popUpTo(TopDestination.HOME.route) { saveState = true }
                            launchSingleTop = true
                            restoreState = true
                        }
                    },
                )
            }

            composable("likes") {
                LikesScreen(
                    onBack = { navController.popBackStack() },
                    onOpenWork = { id -> navController.navigate("work/$id") },
                )
            }

            composable("bookmarks") {
                BookmarksScreen(
                    onBack = { navController.popBackStack() },
                    onOpenWork = { id -> navController.navigate("work/$id") },
                )
            }

            composable("collections") {
                CollectionsScreen(
                    onBack = { navController.popBackStack() },
                    onOpenCollection = { id -> navController.navigate("collection/$id") },
                )
            }

            composable("collection/{collectionId}") { entry ->
                val id = entry.arguments?.getString("collectionId").orEmpty()
                CollectionDetailScreen(
                    collectionId = id,
                    onBack = { navController.popBackStack() },
                    onOpenWork = { wid -> navController.navigate("work/$wid") },
                    onOpenAo3Work = { aid -> navController.navigate("ao3/work/$aid") },
                )
            }

            composable("history") {
                HistoryScreen(
                    onBack = { navController.popBackStack() },
                    onOpenWork = { id -> navController.navigate("work/$id") },
                )
            }

            composable("translations") {
                TranslationsScreen(
                    onBack = { navController.popBackStack() },
                )
            }

            composable("settings") {
                SettingsScreen(
                    onBack = { navController.popBackStack() },
                    onDisconnected = {
                        navController.navigate("connect") {
                            popUpTo(0) { inclusive = true }
                        }
                    },
                )
            }

            composable(
                route = "reader/manga/{workId}?page={page}",
                arguments = listOf(
                    navArgument("workId") { type = NavType.StringType },
                    navArgument("page") { type = NavType.IntType; defaultValue = 0 },
                ),
                enterTransition = { fadeIn(animationSpec = effectsSpec) },
                exitTransition = { fadeOut(animationSpec = fastEffectsSpec) },
                popEnterTransition = { EnterTransition.None },
                popExitTransition = { fadeOut(animationSpec = fastEffectsSpec) },
            ) { entry ->
                val workId = entry.arguments?.getString("workId").orEmpty()
                val page = entry.arguments?.getInt("page") ?: 0
                MangaReaderScreen(
                    workId = workId,
                    initialPage = page,
                    onBack = { navController.popBackStack() },
                    onOpenNeighborWork = { neighborId ->
                        navController.navigate("reader/manga/$neighborId?page=0") {
                            popUpTo("reader/manga/{workId}?page={page}") { inclusive = true }
                        }
                    },
                )
            }

            composable(
                route = "reader/novel/{workId}?chapter={chapter}&original={original}",
                arguments = listOf(
                    navArgument("workId") { type = NavType.StringType },
                    navArgument("chapter") { type = NavType.IntType; defaultValue = 1 },
                    navArgument("original") { type = NavType.BoolType; defaultValue = false },
                ),
                enterTransition = { fadeIn(animationSpec = effectsSpec) },
                exitTransition = { fadeOut(animationSpec = fastEffectsSpec) },
                popEnterTransition = { EnterTransition.None },
                popExitTransition = { fadeOut(animationSpec = fastEffectsSpec) },
            ) { entry ->
                val workId = entry.arguments?.getString("workId").orEmpty()
                val chapter = entry.arguments?.getInt("chapter") ?: 1
                val original = entry.arguments?.getBoolean("original") ?: false
                NovelReaderScreen(
                    workId = workId,
                    initialChapter = chapter,
                    source = "local",
                    initialOriginal = original,
                    onBack = { navController.popBackStack() },
                )
            }

            composable(
                route = "reader/ao3/{workId}?chapter={chapter}&original={original}",
                arguments = listOf(
                    navArgument("workId") { type = NavType.StringType },
                    navArgument("chapter") { type = NavType.IntType; defaultValue = 1 },
                    navArgument("original") { type = NavType.BoolType; defaultValue = false },
                ),
                enterTransition = { fadeIn(animationSpec = effectsSpec) },
                exitTransition = { fadeOut(animationSpec = fastEffectsSpec) },
                popEnterTransition = { EnterTransition.None },
                popExitTransition = { fadeOut(animationSpec = fastEffectsSpec) },
            ) { entry ->
                val workId = entry.arguments?.getString("workId").orEmpty()
                val chapter = entry.arguments?.getInt("chapter") ?: 1
                val original = entry.arguments?.getBoolean("original") ?: false
                NovelReaderScreen(
                    workId = workId,
                    initialChapter = chapter,
                    source = "ao3",
                    initialOriginal = original,
                    onBack = { navController.popBackStack() },
                )
            }
        }
    }
}
