"""Patch SDL 3.2.10's D3D12 GPU backend descriptor-heap handling (idempotent).

Bug: when a GPU descriptor heap overflows in the middle of binding a draw's resources,
D3D12_INTERNAL_SetGPUDescriptorHeaps switches *both* heaps but leaves descriptor tables that
were already set for this draw (e.g. vertex storage buffers, written before the fragment
samplers that overflow the 2048-entry sampler heap) pointing into heaps that are no longer
bound, so shaders read garbage. The overflow check also ignores how many descriptors are about
to be written.

Fix: check capacity against the descriptors to be written, mark every table dirty when heaps
switch, and re-run the graphics/compute resource binding if heaps switched during it.

Bug 2: D3D12_INTERNAL_PushUniformData computes the block size on the current uniform buffer,
then, when that buffer is full, switches to a fresh one from the pool whose currentBlockSize is
0, so writeOffset does not advance after the first push into it: the next push overwrites that
data and the draw issued in between reads the following draw's uniforms (one draw every ~127
pushes per stage; with GPU XF that draw is transformed with another draw's header).

Fix: recompute the block size after switching buffers.

Bug 3: when heaps switch, the previous pair is never returned to the pool, so every overflow leaks
two shader-visible heaps until CreateDescriptorHeap fails and the next bind dereferences NULL.

Fix: keep the replaced heaps on the command buffer and return them when it is cleaned up.

Change 4 (G2C_SDL_KEEP_BINDS, 0 = SDL's own behaviour): graphics pipelines whose shaders have the
same resource counts share one root signature (a small refcounted cache), and binding a pipeline
whose root signature is the one already set in the render pass skips SetGraphicsRootSignature and
leaves every descriptor table and root CBV as it is. The first pipeline of a pass, and a heap
switch, still bind everything.

Usage: python patch_sdl_d3d12.py <SDL source dir>
"""
import os
import sys

MARK = '/* galaxy2coop: descriptor heap switch fix */'
MARK_UB = '/* galaxy2coop: uniform buffer rollover fix */'
MARK_HEAP = '/* galaxy2coop: descriptor heap leak fix */'
MARK_KEEP = '/* galaxy2coop: keep bindings across pipelines */'


def main():
    path = os.path.join(sys.argv[1], 'src', 'gpu', 'd3d12', 'SDL_gpu_d3d12.c')
    s = open(path, encoding='utf-8').read()
    orig = s
    def rep(a, b):
        nonlocal s
        if a not in s:
            raise SystemExit('patch_sdl_d3d12: anchor not found: ' + a[:60])
        s = s.replace(a, b, 1)
    if MARK_UB not in s:
        rep('''    uniformBuffer->drawOffset = uniformBuffer->writeOffset;

    SDL_memcpy(''', '''    ''' + MARK_UB + '''
    /* A buffer fresh from the pool has currentBlockSize 0. */
    uniformBuffer->currentBlockSize = D3D12_INTERNAL_Align(length, 256);

    uniformBuffer->drawOffset = uniformBuffer->writeOffset;

    SDL_memcpy(''')
    if MARK_HEAP not in s:
        rep('''    D3D12DescriptorHeap *gpuDescriptorHeaps[D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER + 1];
''', '''    D3D12DescriptorHeap *gpuDescriptorHeaps[D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER + 1];
    ''' + MARK_HEAP + '''
    D3D12DescriptorHeap **retiredDescriptorHeaps;
    Uint32 retiredDescriptorHeapCount;
    Uint32 retiredDescriptorHeapCapacity;
''')
        rep('''    viewHeap = D3D12_INTERNAL_AcquireGPUDescriptorHeapFromPool(''', '''    /* The GPU may still read the heaps being replaced: they go back when this buffer is done. */
    for (int i = 0; i < 2; i += 1) {
        if (commandBuffer->gpuDescriptorHeaps[i] != NULL) {
            if (commandBuffer->retiredDescriptorHeapCount >= commandBuffer->retiredDescriptorHeapCapacity) {
                commandBuffer->retiredDescriptorHeapCapacity = commandBuffer->retiredDescriptorHeapCapacity ? commandBuffer->retiredDescriptorHeapCapacity * 2 : 16;
                commandBuffer->retiredDescriptorHeaps = (D3D12DescriptorHeap **)SDL_realloc(
                    commandBuffer->retiredDescriptorHeaps,
                    commandBuffer->retiredDescriptorHeapCapacity * sizeof(D3D12DescriptorHeap *));
            }
            commandBuffer->retiredDescriptorHeaps[commandBuffer->retiredDescriptorHeapCount] = commandBuffer->gpuDescriptorHeaps[i];
            commandBuffer->retiredDescriptorHeapCount += 1;
        }
    }

    viewHeap = D3D12_INTERNAL_AcquireGPUDescriptorHeapFromPool(''')
        rep('''    // Return descriptor heaps to pool
''', '''    // Return descriptor heaps to pool
    for (Uint32 i = 0; i < commandBuffer->retiredDescriptorHeapCount; i += 1) {
        D3D12_INTERNAL_ReturnGPUDescriptorHeapToPool(renderer, commandBuffer->retiredDescriptorHeaps[i]);
    }
    commandBuffer->retiredDescriptorHeapCount = 0;
''')
        rep('''    SDL_free(commandBuffer->presentDatas);
''', '''    SDL_free(commandBuffer->retiredDescriptorHeaps);
    SDL_free(commandBuffer->presentDatas);
''')

    if MARK_KEEP not in s:
        rep('''static void D3D12_INTERNAL_DestroyGraphicsRootSignature(
    D3D12GraphicsRootSignature *rootSignature)
{
    if (!rootSignature) {
        return;
    }
    if (rootSignature->handle) {
        ID3D12RootSignature_Release(rootSignature->handle);
    }
    SDL_free(rootSignature);
}
''', '''static void D3D12_INTERNAL_DestroyGraphicsRootSignature(
    D3D12GraphicsRootSignature *rootSignature)
{
    if (!rootSignature) {
        return;
    }
    if (rootSignature->handle) {
        ID3D12RootSignature_Release(rootSignature->handle);
    }
    SDL_free(rootSignature);
}

''' + MARK_KEEP + '''
/* Root signatures shared by pipelines whose shaders have the same resource counts. */
#define G2C_ROOTSIG_CACHE_SIZE 64
typedef struct G2CRootSigEntry
{
    Uint32 key[8];
    D3D12GraphicsRootSignature *rootSignature;
    int refs;
} G2CRootSigEntry;
static G2CRootSigEntry g2cRootSigs[G2C_ROOTSIG_CACHE_SIZE];
static SDL_SpinLock g2cRootSigLock;
static int g2cKeepBinds = -1;

static bool G2C_KeepBinds(void)
{
    if (g2cKeepBinds < 0) {
        const char *value = SDL_getenv("G2C_SDL_KEEP_BINDS");
        g2cKeepBinds = (value != NULL && SDL_atoi(value) == 0) ? 0 : 1;
    }
    return g2cKeepBinds != 0;
}

static void G2C_ReleaseGraphicsRootSignature(D3D12GraphicsRootSignature *rootSignature)
{
    int i;
    bool last = true;
    if (rootSignature == NULL) {
        return;
    }
    SDL_LockSpinlock(&g2cRootSigLock);
    for (i = 0; i < G2C_ROOTSIG_CACHE_SIZE; i += 1) {
        if (g2cRootSigs[i].rootSignature == rootSignature) {
            g2cRootSigs[i].refs -= 1;
            if (g2cRootSigs[i].refs > 0) {
                last = false;
            } else {
                SDL_zero(g2cRootSigs[i]);
            }
            break;
        }
    }
    SDL_UnlockSpinlock(&g2cRootSigLock);
    if (last) {
        D3D12_INTERNAL_DestroyGraphicsRootSignature(rootSignature);
    }
}
''')
        rep('''    D3D12_INTERNAL_DestroyGraphicsRootSignature(graphicsPipeline->rootSignature);
    SDL_free(graphicsPipeline);''', '''    G2C_ReleaseGraphicsRootSignature(graphicsPipeline->rootSignature);
    SDL_free(graphicsPipeline);''')
        rep('''static bool D3D12_INTERNAL_CreateShaderBytecode(''', '''static D3D12GraphicsRootSignature *G2C_AcquireGraphicsRootSignature(
    D3D12Renderer *renderer,
    D3D12Shader *vertexShader,
    D3D12Shader *fragmentShader)
{
    Uint32 key[8];
    D3D12GraphicsRootSignature *created;
    int i, freeSlot = -1;
    if (!G2C_KeepBinds()) {
        return D3D12_INTERNAL_CreateGraphicsRootSignature(renderer, vertexShader, fragmentShader);
    }
    key[0] = vertexShader->num_samplers;
    key[1] = vertexShader->numStorageTextures;
    key[2] = vertexShader->numStorageBuffers;
    key[3] = vertexShader->numUniformBuffers;
    key[4] = fragmentShader->num_samplers;
    key[5] = fragmentShader->numStorageTextures;
    key[6] = fragmentShader->numStorageBuffers;
    key[7] = fragmentShader->numUniformBuffers;
    SDL_LockSpinlock(&g2cRootSigLock);
    for (i = 0; i < G2C_ROOTSIG_CACHE_SIZE; i += 1) {
        if (g2cRootSigs[i].rootSignature != NULL && SDL_memcmp(g2cRootSigs[i].key, key, sizeof(key)) == 0) {
            g2cRootSigs[i].refs += 1;
            created = g2cRootSigs[i].rootSignature;
            SDL_UnlockSpinlock(&g2cRootSigLock);
            return created;
        }
    }
    SDL_UnlockSpinlock(&g2cRootSigLock);

    created = D3D12_INTERNAL_CreateGraphicsRootSignature(renderer, vertexShader, fragmentShader);
    if (created == NULL) {
        return NULL;
    }
    SDL_LockSpinlock(&g2cRootSigLock);
    for (i = 0; i < G2C_ROOTSIG_CACHE_SIZE; i += 1) {
        if (g2cRootSigs[i].rootSignature != NULL && SDL_memcmp(g2cRootSigs[i].key, key, sizeof(key)) == 0) {
            /* Another thread made the same one meanwhile: use theirs. */
            g2cRootSigs[i].refs += 1;
            D3D12GraphicsRootSignature *other = g2cRootSigs[i].rootSignature;
            SDL_UnlockSpinlock(&g2cRootSigLock);
            D3D12_INTERNAL_DestroyGraphicsRootSignature(created);
            return other;
        }
        if (g2cRootSigs[i].rootSignature == NULL && freeSlot < 0) {
            freeSlot = i;
        }
    }
    if (freeSlot >= 0) {
        SDL_memcpy(g2cRootSigs[freeSlot].key, key, sizeof(key));
        g2cRootSigs[freeSlot].rootSignature = created;
        g2cRootSigs[freeSlot].refs = 1;
    }
    SDL_UnlockSpinlock(&g2cRootSigLock);
    return created; /* cache full: this one belongs to its pipeline alone */
}

static bool D3D12_INTERNAL_CreateShaderBytecode(''')
        rep('''    D3D12GraphicsRootSignature *rootSignature = D3D12_INTERNAL_CreateGraphicsRootSignature(
        renderer,
        vertShader,
        fragShader);''', '''    D3D12GraphicsRootSignature *rootSignature = G2C_AcquireGraphicsRootSignature(
        renderer,
        vertShader,
        fragShader);''')
        rep('''    d3d12CommandBuffer->currentGraphicsPipeline = pipeline;

    // Set the pipeline state
    ID3D12GraphicsCommandList_SetPipelineState(d3d12CommandBuffer->graphicsCommandList, pipeline->pipelineState);
    ID3D12GraphicsCommandList_SetGraphicsRootSignature(d3d12CommandBuffer->graphicsCommandList, pipeline->rootSignature->handle);
    ID3D12GraphicsCommandList_IASetPrimitiveTopology(d3d12CommandBuffer->graphicsCommandList, SDLToD3D12_PrimitiveType[pipeline->primitiveType]);

    // Mark that bindings are needed
    d3d12CommandBuffer->needVertexSamplerBind = true;
    d3d12CommandBuffer->needVertexStorageTextureBind = true;
    d3d12CommandBuffer->needVertexStorageBufferBind = true;
    d3d12CommandBuffer->needFragmentSamplerBind = true;
    d3d12CommandBuffer->needFragmentStorageTextureBind = true;
    d3d12CommandBuffer->needFragmentStorageBufferBind = true;

    for (i = 0; i < MAX_UNIFORM_BUFFERS_PER_STAGE; i += 1) {
        d3d12CommandBuffer->needVertexUniformBufferBind[i] = true;
        d3d12CommandBuffer->needFragmentUniformBufferBind[i] = true;
    }
''', '''    D3D12GraphicsPipeline *previousPipeline = d3d12CommandBuffer->currentGraphicsPipeline;
    /* Same root signature as the pipeline bound before in this pass: root arguments stay valid. */
    bool keepBinds = previousPipeline != NULL && previousPipeline->rootSignature == pipeline->rootSignature && G2C_KeepBinds();

    d3d12CommandBuffer->currentGraphicsPipeline = pipeline;

    // Set the pipeline state
    ID3D12GraphicsCommandList_SetPipelineState(d3d12CommandBuffer->graphicsCommandList, pipeline->pipelineState);
    if (!keepBinds) {
        ID3D12GraphicsCommandList_SetGraphicsRootSignature(d3d12CommandBuffer->graphicsCommandList, pipeline->rootSignature->handle);
    }
    if (!keepBinds || previousPipeline->primitiveType != pipeline->primitiveType) {
        ID3D12GraphicsCommandList_IASetPrimitiveTopology(d3d12CommandBuffer->graphicsCommandList, SDLToD3D12_PrimitiveType[pipeline->primitiveType]);
    }

    if (!keepBinds) {
        // Mark that bindings are needed
        d3d12CommandBuffer->needVertexSamplerBind = true;
        d3d12CommandBuffer->needVertexStorageTextureBind = true;
        d3d12CommandBuffer->needVertexStorageBufferBind = true;
        d3d12CommandBuffer->needFragmentSamplerBind = true;
        d3d12CommandBuffer->needFragmentStorageTextureBind = true;
        d3d12CommandBuffer->needFragmentStorageBufferBind = true;

        for (i = 0; i < MAX_UNIFORM_BUFFERS_PER_STAGE; i += 1) {
            d3d12CommandBuffer->needVertexUniformBufferBind[i] = true;
            d3d12CommandBuffer->needFragmentUniformBufferBind[i] = true;
        }
    }
''')
    if MARK in s:
        if s != orig:
            open(path, 'w', encoding='utf-8', newline='').write(s)
            print('SDL D3D12 uniform buffer patch applied')
        else:
            print('SDL D3D12 patch already applied')
        return

    rep('''    ID3D12GraphicsCommandList_SetDescriptorHeaps(
        commandBuffer->graphicsCommandList,
        2,
        heaps);
}''', '''    ID3D12GraphicsCommandList_SetDescriptorHeaps(
        commandBuffer->graphicsCommandList,
        2,
        heaps);

    ''' + MARK + '''
    /* Every descriptor table set so far points into the previous heaps. */
    commandBuffer->needVertexSamplerBind = true;
    commandBuffer->needVertexStorageTextureBind = true;
    commandBuffer->needVertexStorageBufferBind = true;
    commandBuffer->needFragmentSamplerBind = true;
    commandBuffer->needFragmentStorageTextureBind = true;
    commandBuffer->needFragmentStorageBufferBind = true;
    commandBuffer->needComputeSamplerBind = true;
    commandBuffer->needComputeReadOnlyStorageTextureBind = true;
    commandBuffer->needComputeReadOnlyStorageBufferBind = true;
}''')
    rep('''    if (commandBuffer->gpuDescriptorHeaps[heapType]->currentDescriptorIndex >= commandBuffer->gpuDescriptorHeaps[heapType]->maxDescriptors) {''',
        '''    if (commandBuffer->gpuDescriptorHeaps[heapType]->currentDescriptorIndex + resourceHandleCount > commandBuffer->gpuDescriptorHeaps[heapType]->maxDescriptors) {''')
    rep('''static void D3D12_INTERNAL_BindGraphicsResources(
    D3D12CommandBuffer *commandBuffer)
{''', '''static void D3D12_INTERNAL_BindGraphicsResourcesOnce(
    D3D12CommandBuffer *commandBuffer)
{''')
    rep('''static void D3D12_DrawIndexedPrimitives(''', '''static void D3D12_INTERNAL_BindGraphicsResources(
    D3D12CommandBuffer *commandBuffer)
{
    D3D12DescriptorHeap *viewHeap = commandBuffer->gpuDescriptorHeaps[0];
    D3D12DescriptorHeap *samplerHeap = commandBuffer->gpuDescriptorHeaps[1];
    D3D12_INTERNAL_BindGraphicsResourcesOnce(commandBuffer);
    if (viewHeap != NULL && (commandBuffer->gpuDescriptorHeaps[0] != viewHeap || commandBuffer->gpuDescriptorHeaps[1] != samplerHeap)) {
        /* Heaps switched mid-bind: rebind everything into the new heaps. */
        D3D12_INTERNAL_BindGraphicsResourcesOnce(commandBuffer);
    }
}

static void D3D12_DrawIndexedPrimitives(''')
    rep('''static void D3D12_INTERNAL_BindComputeResources(
    D3D12CommandBuffer *commandBuffer)
{''', '''static void D3D12_INTERNAL_BindComputeResourcesOnce(
    D3D12CommandBuffer *commandBuffer)
{''')
    # The compute wrapper goes right before the first function that calls it.
    i = s.index('D3D12_INTERNAL_BindComputeResources(d3d12CommandBuffer);')
    j = s.rindex('\nstatic void ', 0, i)
    s = s[:j] + '''
static void D3D12_INTERNAL_BindComputeResources(
    D3D12CommandBuffer *commandBuffer)
{
    D3D12DescriptorHeap *viewHeap = commandBuffer->gpuDescriptorHeaps[0];
    D3D12DescriptorHeap *samplerHeap = commandBuffer->gpuDescriptorHeaps[1];
    D3D12_INTERNAL_BindComputeResourcesOnce(commandBuffer);
    if (viewHeap != NULL && (commandBuffer->gpuDescriptorHeaps[0] != viewHeap || commandBuffer->gpuDescriptorHeaps[1] != samplerHeap)) {
        D3D12_INTERNAL_BindComputeResourcesOnce(commandBuffer);
    }
}
''' + s[j:]
    open(path, 'w', encoding='utf-8', newline='').write(s)
    print('SDL D3D12 patch applied')


if __name__ == '__main__':
    main()
