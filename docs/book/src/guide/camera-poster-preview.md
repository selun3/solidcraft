# Camera controls preview

This fork-only experiment is off by default. To try it, enable **Experimental camera controls** in **Preferences → Navigation → View**. Choose an orientation indicator there, or choose **None**. The project keeps your original navigator when you turn the experiment back off.

- **Views toolbar:** Front, Right, Top and ISO appear directly above a sufficiently wide viewport. **Views** holds the same presets at compact widths, plus Back, Left, Bottom, opposite, Fit and projection.
- **Views → navigation controls:** orbit by 15°, roll by 90°, look straight at the selection, or open the command palette. The existing mouse gestures and keyboard profiles are unchanged.
- **View angles:** edit yaw, pitch and roll in degrees. The same angle locks as the standard controls still apply.
- **Named Views:** save and name the current framing, then rename or restore a view later. These are stored in the document; the experiment does not add example views or change existing names.
- **Four views:** creates a live CAD grid of Front, Right, Top and ISO. It preserves the original tab and will not replace an existing tiled or orientation-linked layout.
- **Orientation indicator:** axes, gyroscope, artificial horizon, Mecha's middle-finger pose, or a right-hand mnemonic (index X, middle Y, thumb Z). These indicators draw orientation only. They do not consume pointer events or map any part of their drawing to a viewpoint.

This is a usability prototype, not an intellectual-property clearance. It does not implement a cube with selectable faces, edges or corners or modify the existing custom body navigator.
