/*
 * This file is part of Baritone.
 *
 * Baritone is free software: you can redistribute it and/or modify
 * it under the terms of the GNU Lesser General Public License as published by
 * the Free Software Foundation, either version 3 of the License, or
 * (at your option) any later version.
 *
 * Baritone is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
 * GNU Lesser General Public License for more details.
 *
 * You should have received a copy of the GNU Lesser General Public License
 * along with Baritone.  If not, see <https://www.gnu.org/licenses/>.
 */

package baritone.api.utils.gui;

import net.minecraft.client.Minecraft;
import net.minecraft.client.gui.Gui;
import net.minecraft.client.gui.components.toasts.SystemToast;
import net.minecraft.client.gui.components.toasts.ToastManager;
import net.minecraft.network.chat.Component;

import java.lang.reflect.Method;

public class BaritoneToast {
    private static final SystemToast.SystemToastId BARITONE_TOAST_ID = new SystemToast.SystemToastId(5000L);

    /**
     * Resolved toast manager accessor across versions: 26.3 exposes {@code gui.toastManager()},
     * 26.1.x exposes {@code Minecraft.getToastManager()}. Resolved reflectively so a single
     * build targets both versions.
     */
    private static final Method GUI_TOAST_MANAGER;
    private static final Method MC_TOAST_MANAGER;

    static {
        Method gui = null;
        try {
            gui = Gui.class.getMethod("toastManager"); // 26.3+
        } catch (ReflectiveOperationException ignored) {
        }
        Method mc = null;
        try {
            mc = Minecraft.class.getMethod("getToastManager"); // 26.1.x
        } catch (ReflectiveOperationException ignored) {
        }
        GUI_TOAST_MANAGER = gui;
        MC_TOAST_MANAGER = mc;
    }

    public static void addOrUpdate(Component title, Component subtitle) {
        try {
            ToastManager manager;
            if (GUI_TOAST_MANAGER != null) {
                manager = (ToastManager) GUI_TOAST_MANAGER.invoke(Minecraft.getInstance().gui);
            } else {
                manager = (ToastManager) MC_TOAST_MANAGER.invoke(Minecraft.getInstance());
            }
            SystemToast.addOrUpdate(manager, BARITONE_TOAST_ID, title, subtitle);
        } catch (ReflectiveOperationException e) {
            throw new RuntimeException(e);
        }
    }
}
