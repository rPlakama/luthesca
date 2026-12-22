package dev.luthesca.mobile.feature.reader.manga.viewer.webtoon

import android.graphics.ColorFilter
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.Button
import android.widget.FrameLayout
import android.widget.ProgressBar
import androidx.recyclerview.widget.RecyclerView
import dev.luthesca.mobile.core.auth.MangaReaderPrefs
import dev.luthesca.mobile.feature.reader.manga.model.MangaPage
import dev.luthesca.mobile.feature.reader.manga.model.PageLoadState
import dev.luthesca.mobile.feature.reader.manga.model.ViewerItem
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import java.util.WeakHashMap

/**
 * RecyclerView adapter for webtoon / continuous-vertical pages. Each holder observes its
 * [MangaPage.state] flow (download) and delegates bitmap strip decoding to [WebtoonStripImageView];
 * a decode failure (corrupt cache / unsupported image) surfaces an inline "Retry page" button that
 * evicts the cached file and re-downloads via [onRetryPage].
 */
internal class WebtoonAdapter(
    private val scope: CoroutineScope,
    private val isContinuous: Boolean,
    private val onRetryPage: (Int) -> Unit,
) : RecyclerView.Adapter<WebtoonAdapter.PageVH>() {

    private var items: List<ViewerItem> = emptyList()
    private var prefs: MangaReaderPrefs = MangaReaderPrefs()
    private var colorFilter: ColorFilter? = null
    private val boundStripViews = WeakHashMap<WebtoonStripImageView, Boolean>()

    fun submitItems(newItems: List<ViewerItem>) {
        items = newItems
        notifyDataSetChanged()
    }

    fun updateConfig(newPrefs: MangaReaderPrefs, filter: ColorFilter?) {
        val padChanged = prefs.webtoonSidePaddingPercent != newPrefs.webtoonSidePaddingPercent
        prefs = newPrefs
        colorFilter = filter
        updateColorFilter(filter)
        if (padChanged) notifyDataSetChanged()
    }

    fun updateColorFilter(filter: ColorFilter?) {
        colorFilter = filter
        boundStripViews.keys.forEach { it.setPageColorFilter(filter) }
    }

    override fun getItemCount(): Int = items.size

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): PageVH {
        val ctx = parent.context
        val frame = FrameLayout(ctx).apply {
            layoutParams = RecyclerView.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
        }
        return PageVH(frame, scope, boundStripViews, onRetryPage)
    }

    override fun onBindViewHolder(holder: PageVH, position: Int) {
        val item = items[position]
        val page = when (item) {
            is ViewerItem.SinglePage -> item.page
            is ViewerItem.SpreadPage -> item.first
        }
        val screenW = holder.itemView.resources.displayMetrics.widthPixels
        val sidePadPx = (screenW * prefs.webtoonSidePaddingPercent.coerceIn(0, 25)) / 100
        val bottomGapPx = if (isContinuous) 0 else (15 * holder.itemView.resources.displayMetrics.density).toInt()
        holder.bind(page, sidePadPx, bottomGapPx, colorFilter)
    }

    override fun onViewRecycled(holder: PageVH) {
        holder.unbind()
        super.onViewRecycled(holder)
    }

    class PageVH(
        private val container: FrameLayout,
        private val scope: CoroutineScope,
        private val registry: WeakHashMap<WebtoonStripImageView, Boolean>,
        private val onRetryPage: (Int) -> Unit,
    ) : RecyclerView.ViewHolder(container) {

        private var job: Job? = null
        private val stripView = WebtoonStripImageView(container.context).apply {
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
            )
        }
        private val progressBar = ProgressBar(container.context).apply {
            isIndeterminate = true
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER,
            )
        }
        private val retryButton = Button(container.context).apply {
            text = "Retry page"
            visibility = View.GONE
            layoutParams = FrameLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT,
                ViewGroup.LayoutParams.WRAP_CONTENT,
                Gravity.CENTER,
            )
        }

        init {
            container.addView(stripView)
            container.addView(progressBar)
            container.addView(retryButton)
            registry[stripView] = true
        }

        fun bind(page: MangaPage, sidePadPx: Int, bottomGapPx: Int, filter: ColorFilter?) {
            unbind()
            val lp = container.layoutParams as RecyclerView.LayoutParams
            lp.setMargins(sidePadPx, 0, sidePadPx, bottomGapPx)
            container.layoutParams = lp

            stripView.setAspectHint(page.width, page.height)
            stripView.setPageColorFilter(filter)
            retryButton.setOnClickListener { onRetryPage(page.index) }

            job = scope.launch {
                page.state.collect { state ->
                    when (state) {
                        PageLoadState.Queue, is PageLoadState.Loading -> {
                            progressBar.visibility = View.VISIBLE
                            retryButton.visibility = View.GONE
                        }

                        is PageLoadState.Error -> {
                            progressBar.visibility = View.GONE
                            retryButton.visibility = View.VISIBLE
                        }

                        is PageLoadState.Ready -> {
                            progressBar.visibility = View.GONE
                            retryButton.visibility = View.GONE
                            // Decode failure -> surface the retry affordance (evicts cached file).
                            stripView.loadFile(state.file, scope) {
                                progressBar.visibility = View.GONE
                                retryButton.visibility = View.VISIBLE
                            }
                        }
                    }
                }
            }
        }

        fun unbind() {
            job?.cancel()
            job = null
            stripView.clear()
        }
    }
}
