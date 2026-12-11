package io.github.finmoor.kuai

import android.net.ConnectivityManager
import android.net.Network
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import io.github.finmoor.kuai.ui.App
import io.github.finmoor.kuai.ui.KuaiTheme
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val kuai get() = application as Kuai

    /** 默认网络换了（Wi-Fi 和移动数据之间）：让核心重新选线路。注册时立刻来的那一次不算。 */
    private val network = object : ConnectivityManager.NetworkCallback() {
        private var last: Network? = null

        override fun onAvailable(network: Network) {
            val before = last
            last = network
            if (before != null && before != network) {
                android.util.Log.i(Kuai.TAG, "默认网络换了：$before -> $network")
                kuai.core?.networkChanged()
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        getSystemService(ConnectivityManager::class.java).registerDefaultNetworkCallback(network)
        // 显示着时每秒重算一次状态（「静默 3 分钟」的时长会变）
        lifecycleScope.launch(Dispatchers.Default) {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                while (true) {
                    kuai.core?.tick()
                    delay(1000)
                }
            }
        }
        setContent {
            KuaiTheme {
                App(kuai)
            }
        }
    }

    override fun onStart() {
        super.onStart()
        kuai.setForeground(true)
    }

    override fun onStop() {
        super.onStop()
        kuai.setForeground(false)
    }

    override fun onDestroy() {
        getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(network)
        super.onDestroy()
    }
}
