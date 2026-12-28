<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { commands } from '../bindings.ts'
import { NButton, useMessage } from 'naive-ui'
import { useStore } from '../store.ts'

const store = useStore()
const message = useMessage()

const total = ref(0)
const source = ref('')
const images = ref<(string | undefined)[]>([])
const loadingInfo = ref(false)
let generation = 0

const chapterIndex = computed(() => {
  if (store.reading === undefined) return -1
  return store.reading.chapters.findIndex((c) => c.chapterId === store.reading!.chapterId)
})
const chapterTitle = computed(() => store.reading?.chapters[chapterIndex.value]?.chapterTitle ?? '')

async function loadChapter() {
  if (store.reading === undefined) return
  const gen = ++generation
  const { comicId, chapterId } = store.reading
  total.value = 0
  images.value = []
  loadingInfo.value = true
  const info = await commands.readerChapterInfo(comicId, chapterId)
  if (gen !== generation) return
  loadingInfo.value = false
  if (info.status === 'error') {
    message.error(`获取章节失败：${info.error.message}`)
    return
  }
  total.value = info.data.total
  source.value = info.data.source
  images.value = new Array(info.data.total).fill(undefined)
  // 4 路并发逐页拉图，先到的先显示
  let next = 0
  async function worker() {
    while (gen === generation && next < total.value) {
      const page = next++
      const r = await commands.readerImage(comicId, chapterId, page)
      if (gen !== generation) return
      if (r.status === 'ok') images.value[page] = r.data
    }
  }
  await Promise.all([worker(), worker(), worker(), worker()])
}

function gotoChapter(offset: number) {
  if (store.reading === undefined) return
  const target = store.reading.chapters[chapterIndex.value + offset]
  if (target === undefined) return
  store.reading = { ...store.reading, chapterId: target.chapterId }
}

function close() {
  generation++
  store.reading = undefined
}

function onKey(e: KeyboardEvent) {
  if (e.key === 'Escape') close()
}

watch(
  () => store.reading?.chapterId,
  (v) => {
    if (v !== undefined) loadChapter()
  },
  { immediate: true },
)
watch(
  () => store.reading !== undefined,
  (open) => {
    if (open) window.addEventListener('keydown', onKey)
    else window.removeEventListener('keydown', onKey)
  },
)
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))
</script>

<template>
  <div v-if="store.reading !== undefined" class="fixed inset-0 z-50 flex flex-col bg-black">
    <div class="flex items-center gap-2 px-3 py-2 text-white">
      <span class="font-bold truncate">{{ store.reading.comicName }} · {{ chapterTitle }}</span>
      <span v-if="source" class="text-gray-400 text-sm whitespace-nowrap">
        {{ source === 'local' ? '本地已下载' : '在线' }} · 共 {{ total }} 页
      </span>
      <div class="ml-auto flex gap-1">
        <n-button size="small" :disabled="chapterIndex <= 0" @click="gotoChapter(-1)">上一话</n-button>
        <n-button
          size="small"
          :disabled="chapterIndex < 0 || chapterIndex >= store.reading.chapters.length - 1"
          @click="gotoChapter(1)">
          下一话
        </n-button>
        <n-button size="small" type="primary" @click="close">关闭 (Esc)</n-button>
      </div>
    </div>
    <div class="flex-1 overflow-auto">
      <div class="mx-auto flex flex-col items-center" style="max-width: 900px">
        <div v-if="loadingInfo" class="text-gray-400 py-8">加载中…</div>
        <template v-for="(src, i) in images" :key="i">
          <img v-if="src" :src="src" alt="" class="w-full block" style="height: auto; flex: none" />
          <div v-else class="w-full text-center text-gray-500 py-10">第 {{ i + 1 }} 页加载中…</div>
        </template>
      </div>
    </div>
  </div>
</template>
