<script setup lang="ts">
import { ref, watch } from 'vue'
import { commands } from '../../bindings.ts'
import { useStore } from '../../store.ts'
import { PhFolderOpen, PhHeart } from '@phosphor-icons/vue'
import IconButton from '../../components/IconButton.vue'
import ChapterDownloadPanel from './components/ChapterDownloadPanel.vue'
import ChapterExportPanel from './components/ChapterExportPanel.vue'
import ChapterReadPanel from './components/ChapterReadPanel.vue'
import { NButton, NEmpty, useMessage } from 'naive-ui'

export type ChapterPaneMode = 'download' | 'export' | 'read'

const store = useStore()
const message = useMessage()

const chapterPaneMode = ref<ChapterPaneMode>('download')
const togglingFavorite = ref(false)

watch(
  () => store.pickedComic,
  () => {
    chapterPaneMode.value = 'download'
  },
)

async function reloadPickedComic() {
  if (store.pickedComic === undefined) {
    return
  }

  const result = await commands.getComic(store.pickedComic.id)
  if (result.status === 'error') {
    console.error(result.error)
    return
  }

  store.pickedComic = result.data
}

async function toggleFavorite() {
  if (store.pickedComic === undefined || togglingFavorite.value) {
    return
  }

  togglingFavorite.value = true
  try {
    const result = await commands.toggleFavoriteComic(store.pickedComic.id)
    if (result.status === 'error') {
      message.error(`收藏/取消收藏失败：${result.error.message}`)
      return
    }
    // 以服务端实际执行的操作为准更新状态
    store.pickedComic.is_favorite = result.data.type === 'add'
    message.success(store.pickedComic.is_favorite ? '已收藏' : '已取消收藏')
  } finally {
    togglingFavorite.value = false
  }
}

async function showComicDownloadDirInFileManager() {
  if (store.pickedComic === undefined) {
    return
  }

  const comicDownloadDir = store.pickedComic.comicDownloadDir
  if (comicDownloadDir === undefined || comicDownloadDir === null) {
    console.error('comicDownloadDir的值为undefined或null')
    return
  }

  const result = await commands.showPathInFileManager(comicDownloadDir)
  if (result.status === 'error') {
    console.error(result.error)
  }
}
</script>

<template>
  <div class="h-full flex flex-col box-border">
    <n-empty v-if="store.pickedComic === undefined" description="请先选择漫画(搜索、收藏夹、每周必看、本地库存)" />
    <template v-else>
      <ChapterDownloadPanel
        v-if="chapterPaneMode === 'download'"
        v-model:chapter-pane-mode="chapterPaneMode"
        :reload="reloadPickedComic" />
      <ChapterExportPanel
        v-else-if="chapterPaneMode === 'export'"
        v-model:chapter-pane-mode="chapterPaneMode"
        :reload="reloadPickedComic" />
      <ChapterReadPanel v-else v-model:chapter-pane-mode="chapterPaneMode" />

      <div class="flex p-2 pt-0">
        <img
          class="w-24 mr-4 object-cover"
          :src="`https://cdn-msp3.18comic.vip/media/albums/${store.pickedComic.id}_3x4.jpg`"
          alt=""
          referrerpolicy="no-referrer" />
        <div class="flex flex-col w-full">
          <span class="font-bold text-lg line-clamp-2">{{ store.pickedComic.name }}</span>
          <span class="text-red">作者：{{ store.pickedComic.author }}</span>
          <span class="text-gray">标签：{{ store.pickedComic.tags }}</span>
          <div class="mt-auto flex items-center gap-2">
            <n-button
              size="small"
              :type="store.pickedComic.is_favorite ? 'error' : 'default'"
              :loading="togglingFavorite"
              @click="toggleFavorite">
              <template #icon>
                <PhHeart :size="16" :weight="store.pickedComic.is_favorite ? 'fill' : 'regular'" />
              </template>
              {{ store.pickedComic.is_favorite ? '已收藏' : '收藏' }}
            </n-button>
            <IconButton
              v-if="store.pickedComic.isDownloaded"
              title="打开下载目录"
              @click="showComicDownloadDirInFileManager">
              <PhFolderOpen :size="24" />
            </IconButton>
          </div>
        </div>
      </div>
    </template>
  </div>
</template>
