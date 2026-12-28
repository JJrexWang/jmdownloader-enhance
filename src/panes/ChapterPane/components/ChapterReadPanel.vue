<script setup lang="ts">
import { computed } from 'vue'
import { NButton, NRadioButton, NRadioGroup } from 'naive-ui'
import { useStore } from '../../../store.ts'
import { ChapterPaneMode } from '../ChapterPane.vue'

const store = useStore()
const chapterPaneMode = defineModel<ChapterPaneMode>('chapterPaneMode', { required: true })
const chapterInfos = computed(() => store.pickedComic?.chapterInfos ?? [])

function read(chapterId: number) {
  if (store.pickedComic === undefined) return
  store.reading = {
    comicId: store.pickedComic.id,
    comicName: store.pickedComic.name,
    chapterId,
    chapters: chapterInfos.value,
  }
}
</script>

<template>
  <div v-if="store.pickedComic !== undefined" class="flex-1 flex flex-col overflow-auto">
    <div class="flex items-center select-none pt-2 gap-1 px-2">
      <n-radio-group v-model:value="chapterPaneMode" size="small">
        <n-radio-button value="download">下载</n-radio-button>
        <n-radio-button value="export">导出</n-radio-button>
        <n-radio-button value="read">阅读</n-radio-button>
      </n-radio-group>
      <span class="text-gray text-sm">点章节开始阅读，已下载章节优先本地</span>
    </div>
    <div class="box-border p-2 overflow-auto h-full">
      <div class="grid grid-cols-3 gap-1.5 w-full">
        <n-button
          v-for="chapter in chapterInfos"
          :key="chapter.chapterId"
          size="small"
          :type="chapter.isDownloaded ? 'success' : 'primary'"
          @click="read(chapter.chapterId)">
          {{ chapter.chapterTitle }}
        </n-button>
      </div>
    </div>
  </div>
</template>
