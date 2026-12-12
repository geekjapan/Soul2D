English | [日本語](../ja/03-animation-media.md)

# Animate images, guides and sound

You can start with a blank INX project or an existing model. This exercise moves an image across the model,
adds a guide for alignment and fades in a WAV file. All editing takes place in Soul2D. You need a local PNG
or JPEG and a WAV file. Keep them in place after saving because INX links these files by absolute path.

## Create the clip

1. Open your model or choose **New**. Enter a clip name and choose **Create animation**.
2. Pause on frame 0. Open **Timeline > Media tracks**. In **Local media file**, enter the image path
   and click **Add image**. If the model covers the image, click **In front of model**.
3. Select **x** under **Image channel**. Enter `-20` in **Image key value**, then **Set image key**.
4. Move to frame 20. Set another x key at `20`. With **Linear** selected, frame 10 shows the image centered at x = 0.
   The two keys remain editable. Setting a key again replaces its value.

Finish editing a value before saving. If the frame or selected track changes while you type, return to that
target or choose **Reset media fields**. After a document edit, reset the fields and review the current key.

Use **y** for vertical movement, **rotate** for degrees and **opacity** for a value between 0 and 1.
**scale** sets world units per image pixel. **scaleX** and **scaleY** multiply it independently.
**shear** shifts x in proportion to y. **anchorX** and **anchorY** move the pivot in pixels from the image center.
Interpolation applies to one channel. **Bezier** also offers tension for the segment arriving at a key.
**Delete media key** removes one key. **Delete image channel** removes every key for the selected property.

## Add a guide and model movement

Choose **Add guide** to place a reference image in front of the model. It can move like any other image.
Use **Include in export** to turn a guide into a regular image or **Use as guide** to reverse this change.
Check the ordinary viewport when aligning layers. Solo and onion skin omit these overlays.

Use the same timeline for model parameters. For vertex animation, choose **Form edits** and enable
**Edit forms in the viewport**. Select a part, move a vertex at a whole frame and repeat at another frame.
An INX clip can combine these edits with image and sound tracks.

## Fade in a WAV

1. Move to frame 5, enter the WAV path and choose **Add WAV**. Audio frame 0 now falls on clip frame 5.
2. Type `-24` in **Volume (dB)** and choose **Set volume key**. Move to clip frame 15 and set another key at `-4`.
3. With **LINEAR**, clip frame 10 shows -14 dB. **STEP** holds the earlier value until the next key.
4. **Set fixed volume** sets the level used when no keys remain. **Start here** moves the sound and all its keys.
   A track accepts up to 128 volume keys from -48 to +6 dB. Keys must fit inside the clip.

The editor shows programmed gain while scrubbing. To hear the mix, add a camera to your model if needed
and export a video with audio using FFmpeg. A muted track, a track in a hidden group and a guide are omitted.
An explicit soundtrack chosen at export replaces the clip mix. Review any missing-file warnings.

## Save and check

Save as `.inx` and reopen it. Inspect frame 10 and both endpoints, then delete a media track and try **Undo**
and **Redo**. Linked files stay in place. Save your INX project before switching documents.

## Work with a separate linked project

**Create linked animation** starts a separate document for supported CAN3 workflows. This is a Soul2D project,
with no guarantee that another editor will accept it. In **CAN3 source / edit anchors**, choose **Link files**, link a resource,
then **Add CAN3 track**. The resource determines whether it is a Model, Image, Guide or Sound track.
**Linked preview** opens in the main panel without a model. With a model attached, open it in the outline.
Set **Preview file** and choose **Use file** for each image or guide. Preview images are session-only.
Audio is shown as a dB level. Imported CAN3 Sound tracks retain fixed volume only.
Use INX for vertex keys and video output.

## Animate a runtime model without a CMO3

1. Choose **Create linked animation**. In **Link files**, enter the path of a permitted
   `.model3.json` in **Resource path** and click **Link Model**. Keep the referenced
   `.moc3` and PNGs together. Add a model track with **Add CAN3 track**.
2. In **Live2D native preview**, enter the same manifest path. Select the track's resource
   under **Resource binding** and click **Attach linked file**. Repeat this attachment when
   you reopen the project. Soul2D does not open a stored path automatically.
3. Under **New CAN3 model curve**, select the track and a parameter. Choose **Add CAN3 curve**,
   then add two keys with different values and move the playhead between them. For a Part,
   select **PartOpacity** and **Refresh Part choices**. Use values from 0 to 1.
4. Save the animation project to retain the original curves. For an independent model and
   animation, [export an animated INX](03-standalone-model.md#save-a-model-and-its-animation-together).

Soul2D projects can store the IDs created for runtime packages. For an imported CAN3, attach a
matching runtime model to play the existing curves or export an INX. Adding new curves directly
to such a source requires a CMO3.

### Preview physics

If the model comes with a `.physics3.json` file, attach the model as in step 2 above.
In **Live2D native preview**, expand **Physics3**, enter the settings file path and
choose **Attach Physics3**. Set an input used by the model, such as head tilt.
Click **Step Physics3** several times. Each click advances the simulation by 1/60
second. **Reset Physics3** clears the simulation and keeps your manual inputs.

The attachment lasts for this session. Keep the settings file with the model and
reattach it after reopening. The animated INX copy does not include these physics settings.
