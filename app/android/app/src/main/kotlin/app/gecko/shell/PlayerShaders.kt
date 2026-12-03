package app.gecko.shell

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapShader
import android.graphics.Color
import android.graphics.Paint
import android.graphics.RuntimeShader
import android.graphics.Shader
import android.os.Build
import android.view.Choreographer
import androidx.annotation.RequiresApi
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import io.flutter.view.TextureRegistry

/**
 * Runtime AGSL shaders for Gecko players (channel `app.gecko/shaders`).
 *
 * Flutter can only use shaders compiled into the app, so a player's own
 * `.agsl` files are compiled here with Android's RuntimeShader (Android 13+)
 * and drawn into a Flutter texture every frame. `size` and `time` are set
 * here; everything else (levels, progress, colours, the player's own
 * uniforms) comes from Dart. `uniform shader x;` inputs are bound to
 * pictures (the cover, or a picture from the package).
 */
class PlayerShaders(private val textures: TextureRegistry) : MethodChannel.MethodCallHandler {
    private val views = HashMap<Long, Any>()

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        if (Build.VERSION.SDK_INT < 33) {
            if (call.method == "create") result.success(mapOf("error" to "Shaders need Android 13 or newer"))
            else result.success(null)
            return
        }
        handle(call, result)
    }

    @RequiresApi(33)
    private fun handle(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "create" -> {
                val source = call.argument<String>("source") ?: ""
                if (source.length > 64 * 1024) {
                    result.success(mapOf("error" to "Shader is larger than 64 KB"))
                    return
                }
                val view = try {
                    ShaderTexture(textures.createSurfaceProducer(), source)
                } catch (e: Throwable) {
                    result.success(mapOf("error" to (e.message ?: e.toString())))
                    return
                }
                views[view.id] = view
                result.success(
                    mapOf(
                        "id" to view.id,
                        "uniforms" to view.uniforms.map { mapOf("name" to it.name, "size" to it.size, "color" to it.color) },
                        "inputs" to view.inputs,
                    ),
                )
            }
            "resize" -> {
                view(call)?.resize(call.argument<Int>("width") ?: 1, call.argument<Int>("height") ?: 1)
                result.success(null)
            }
            "uniforms" -> {
                val values = call.argument<Map<String, List<Double>>>("values") ?: emptyMap()
                view(call)?.setUniforms(values)
                result.success(null)
            }
            "image" -> {
                val name = call.argument<String>("name") ?: ""
                val path = call.argument<String>("path")
                view(call)?.setImage(name, path)
                result.success(null)
            }
            "running" -> {
                view(call)?.setRunning(call.argument<Boolean>("on") ?: true)
                result.success(null)
            }
            "dispose" -> {
                val id = (call.argument<Number>("id"))?.toLong()
                (views.remove(id) as? ShaderTexture)?.release()
                result.success(null)
            }
            else -> result.notImplemented()
        }
    }

    @RequiresApi(33)
    private fun view(call: MethodCall): ShaderTexture? =
        views[(call.argument<Number>("id"))?.toLong()] as? ShaderTexture

    fun disposeAll() {
        if (Build.VERSION.SDK_INT >= 33) for (v in views.values) (v as? ShaderTexture)?.release()
        views.clear()
    }
}

private class UniformInfo(val name: String, val size: Int, val color: Boolean, val int: Boolean = false)

@RequiresApi(33)
private class ShaderTexture(
    private val producer: TextureRegistry.SurfaceProducer,
    source: String,
) : Choreographer.FrameCallback {
    private val shader = RuntimeShader(source)
    private val paint = Paint().apply { shader = this@ShaderTexture.shader }
    val id: Long = producer.id()
    val uniforms: List<UniformInfo> = parseUniforms(source)
    val inputs: List<String> = Regex("""uniform\s+shader\s+(\w+)\s*;""").findAll(source).map { it.groupValues[1] }.toList()
    private val declared = uniforms.associateBy { it.name }
    private val start = System.nanoTime()
    private var width = 1
    private var height = 1
    private var running = true
    private var posted = false
    private var released = false
    private val bitmaps = HashMap<String, Bitmap>()

    init {
        producer.setSize(1, 1)
        // Inputs draw transparent until a picture arrives.
        val empty = Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888)
        for (name in inputs) shader.setInputShader(name, BitmapShader(empty, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP))
        producer.setCallback(object : TextureRegistry.SurfaceProducer.Callback {
            override fun onSurfaceAvailable() = schedule()
            override fun onSurfaceCleanup() {}
        })
        schedule()
    }

    fun resize(w: Int, h: Int) {
        width = w.coerceIn(1, 4096)
        height = h.coerceIn(1, 4096)
        producer.setSize(width, height)
        schedule()
    }

    fun setRunning(on: Boolean) {
        running = on
        schedule()
    }

    fun setUniforms(values: Map<String, List<Double>>) {
        for ((name, v) in values) {
            val info = declared[name] ?: continue
            try {
                if (info.int) {
                    val n = IntArray(info.size) { i -> v.getOrNull(i)?.toInt() ?: 0 }
                    shader.setIntUniform(name, n)
                } else if (info.color) {
                    val c = FloatArray(4) { i -> v.getOrNull(i)?.toFloat() ?: if (i == 3) 1f else 0f }
                    shader.setColorUniform(name, Color.pack(c[0], c[1], c[2], c[3]))
                } else {
                    val f = FloatArray(info.size) { i -> v.getOrNull(i)?.toFloat() ?: 0f }
                    shader.setFloatUniform(name, f)
                }
            } catch (_: Throwable) {
            }
        }
    }

    fun setImage(name: String, path: String?) {
        if (name !in inputs) return
        val bmp = path?.let { decode(it) } ?: Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888)
        bitmaps.put(name, bmp)?.let { if (it != bmp) it.recycle() }
        try {
            shader.setInputShader(name, BitmapShader(bmp, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP))
        } catch (_: Throwable) {
        }
        // Tell the shader how big the picture is, if it asks (`coverSize`).
        setUniforms(mapOf("${name}Size" to listOf(bmp.width.toDouble(), bmp.height.toDouble())))
    }

    private fun decode(path: String): Bitmap? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(path, bounds)
        if (bounds.outWidth <= 0) return null
        var sample = 1
        while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= 1024) sample *= 2
        return BitmapFactory.decodeFile(path, BitmapFactory.Options().apply { inSampleSize = sample })
    }

    private fun schedule() {
        if (released || posted || !running) return
        posted = true
        Choreographer.getInstance().postFrameCallback(this)
    }

    override fun doFrame(frameTimeNanos: Long) {
        posted = false
        if (released || !running) return
        draw()
        schedule()
    }

    private fun draw() {
        val surface = producer.surface ?: return
        if (!surface.isValid) return
        if ("time" in declared) shader.setFloatUniform("time", (System.nanoTime() - start) / 1e9f)
        declared["size"]?.let {
            if (it.size >= 2) shader.setFloatUniform("size", width.toFloat(), height.toFloat())
        }
        val canvas = try {
            surface.lockHardwareCanvas()
        } catch (_: Throwable) {
            return
        }
        try {
            canvas.drawColor(Color.TRANSPARENT, android.graphics.PorterDuff.Mode.CLEAR)
            canvas.drawPaint(paint)
        } finally {
            surface.unlockCanvasAndPost(canvas)
        }
    }

    fun release() {
        released = true
        producer.release()
        for (b in bitmaps.values) b.recycle()
        bitmaps.clear()
    }

    companion object {
        private val uniformRe = Regex(
            """uniform\s+(layout\s*\(\s*color\s*\)\s+)?(float|half|vec|int)([234])?\s+(\w+)\s*;""",
        )

        fun parseUniforms(src: String): List<UniformInfo> =
            uniformRe.findAll(src).map { m ->
                val n = m.groupValues[3].toIntOrNull() ?: 1
                UniformInfo(m.groupValues[4], n, m.groupValues[1].isNotEmpty(), m.groupValues[2] == "int")
            }.filter { it.name.isNotEmpty() }.toList()
    }
}
