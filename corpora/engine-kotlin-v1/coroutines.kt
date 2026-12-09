package com.example.async

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow

class Repository(private val api: Api, private val dispatcher: CoroutineDispatcher = Dispatchers.IO) {

    suspend fun load(id: Long): Item = withContext(dispatcher) {
        val raw = api.fetch(id)
        Item(raw.id, raw.title)
    }

    fun stream(): Flow<Int> = flow {
        for (i in 1..3) {
            delay(100)
            emit(i)
        }
    }

    suspend fun loadAll(ids: List<Long>): List<Item> = coroutineScope {
        ids.map { id ->
            async { load(id) }
        }.awaitAll()
    }
}

interface Api {
    suspend fun fetch(id: Long): RawItem
}

data class RawItem(val id: Long, val title: String)
data class Item(val id: Long, val title: String)

fun main() = runBlocking {
    val job = launch {
        repeat(5) { i ->
            println("tick $i")
            delay(50L)
        }
    }
    val deferred: Deferred<Int> = async(start = CoroutineStart.LAZY) {
        42
    }
    println(deferred.await())
    job.cancelAndJoin()
    try {
        withTimeout(1000) {
            delay(2000)
        }
    } catch (e: TimeoutCancellationException) {
        println("timed out: ${e.message}")
    }
}
