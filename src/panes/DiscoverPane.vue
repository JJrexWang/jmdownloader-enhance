<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { commands, SearchSort } from '../bindings.ts'
import { NButton, NPagination, useMessage } from 'naive-ui'
import ComicCard from '../components/ComicCard.vue'
import { useStore } from '../store.ts'

const store = useStore()
const message = useMessage()

// 官网分类（slug 与官网 /categories 一致），空字符串=全部
const categories = [
  { label: '全部', value: '' },
  { label: '同人', value: 'doujin' },
  { label: '单本', value: 'single' },
  { label: '短篇', value: 'short' },
  { label: '其他类', value: 'another' },
  { label: '韩漫', value: 'hanman' },
  { label: 'English Manga', value: 'meiman' },
]
const sorts: { label: string; value: SearchSort }[] = [
  { label: '最新上架', value: 'Latest' },
  { label: '最多观看', value: 'View' },
  { label: '最多喜欢', value: 'Like' },
]

const category = ref('')
const sort = ref<SearchSort>('Latest')
const page = ref(1)
const loading = ref(false)
const errorText = ref('')

const pageCount = computed(() => {
  if (store.discoverResult === undefined) return 0
  return Math.ceil(store.discoverResult.total / 80)
})

async function load(p: number) {
  if (loading.value) return
  loading.value = true
  errorText.value = ''
  page.value = p
  const result = await commands.discover(p, sort.value, category.value)
  loading.value = false
  if (result.status === 'error') {
    errorText.value = `加载失败：${result.error.message}`
    message.error('发现列表加载失败')
    return
  }
  if ('SearchResult' in result.data) {
    store.discoverResult = result.data.SearchResult
  }
}

function pickCategory(v: string) {
  category.value = v
  load(1)
}
function pickSort(v: SearchSort) {
  sort.value = v
  load(1)
}

onMounted(() => {
  if (store.discoverResult === undefined) load(1)
})
</script>

<template>
  <div class="h-full flex flex-col gap-2">
    <div class="flex flex-wrap gap-1 box-border px-2 pt-2">
      <n-button
        v-for="c in categories"
        :key="c.value"
        size="small"
        :type="category === c.value ? 'primary' : 'default'"
        @click="pickCategory(c.value)">
        {{ c.label }}
      </n-button>
    </div>
    <div class="flex flex-wrap gap-1 box-border px-2">
      <n-button
        v-for="s in sorts"
        :key="s.value"
        size="small"
        :type="sort === s.value ? 'primary' : 'default'"
        @click="pickSort(s.value)">
        {{ s.label }}
      </n-button>
      <n-button size="small" :loading="loading" @click="load(page)">刷新</n-button>
    </div>

    <div v-if="errorText" class="box-border px-2 text-red">{{ errorText }}</div>
    <div v-else-if="loading && store.discoverResult === undefined" class="box-border px-2 text-gray">加载中…</div>
    <div v-else-if="store.discoverResult !== undefined" class="flex flex-col gap-row-2 overflow-auto box-border px-2">
      <ComicCard
        v-for="comicInSearch in store.discoverResult.content"
        :key="comicInSearch.id"
        :comic-id="comicInSearch.id"
        :comic-title="comicInSearch.name"
        :comic-author="comicInSearch.author"
        :comic-category="comicInSearch.category"
        :comic-category-sub="comicInSearch.categorySub"
        :comic-downloaded="comicInSearch.isDownloaded"
        :comic-download-dir="comicInSearch.comicDownloadDir"
        :comic-favorite="comicInSearch.isFavorite" />
      <div v-if="store.discoverResult.content.length === 0" class="text-gray">无结果</div>
    </div>

    <n-pagination
      v-if="pageCount > 0"
      class="box-border p-2 pt-0 mt-auto"
      :page-count="pageCount"
      :page="page"
      @update:page="load($event)" />
  </div>
</template>
