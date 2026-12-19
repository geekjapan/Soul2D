// Classic worker so the optional MediaPipe WASM loader can use importScripts.
let group, face, pose, hands
onmessage = async ({data}) => {
    try {
        if (data.init) {
            const mp = await import('/vision/vision_bundle.mjs')
            const files = await mp.FilesetResolver.forVisionTasks('/vision/wasm')
            const options = name=>({runningMode:'VIDEO', baseOptions:{modelAssetPath:'/vision/'+name+'.task'}})
            group = data.group
            if (group==='body') {
                pose = await mp.PoseLandmarker.createFromOptions(files,options('pose_landmarker_lite'))
                hands = await mp.HandLandmarker.createFromOptions(files,{...options('hand_landmarker'),numHands:2})
            } else {
                face = await mp.FaceLandmarker.createFromOptions(files,{
                    ...options('face_landmarker'),outputFaceBlendshapes:true,outputFacialTransformationMatrixes:true,
                })
            }
            postMessage({ready:true,group})
            return
        }
        const {image,t} = data
        if (face) {
            const f = face.detectForVideo(image,t)
            postMessage({group,t,matrix:f.facialTransformationMatrixes[0]?.data,
                blend:Object.fromEntries((f.faceBlendshapes[0]?.categories||[]).map(c=>[c.categoryName,c.score]))})
        } else {
            const p = pose.detectForVideo(image,t)
            const h = hands.detectForVideo(image,t)
            postMessage({group,t,aspect:image.width/image.height,pose:p.landmarks[0],poseWorld:p.worldLandmarks[0],
                hands:h.landmarks.map((points,i)=>{
                    const label=h.handedness[i]?.[0]
                    return {points,world:h.worldLandmarks[i],side:label?.categoryName,score:label?.score}
                })})
        }
    } catch (e) {
        postMessage({group,error:String(e)})
    } finally {
        data.image?.close()
    }
}
